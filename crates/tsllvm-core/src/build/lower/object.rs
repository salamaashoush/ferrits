//! The `Object` statics.

use std::sync::Arc;
use super::super::*;
use super::{Args, Cx, Passed};

/// `Object.freeze(x)` returning `x` unchanged.
///
/// Lowered via `Args` so direct calls, first-class `Object.freeze` values,
/// and interface witnesses all share one lowering.
pub fn freeze<'a>(b: &mut Builder<'a>, cx: Args<'a>) -> R<(RValue, Ty, Repr)> {
    let Some(arg) = cx.at(0) else {
        return Ok((RValue::Use(Operand::Const(Const::Undef)), Ty::Undef, Repr::F64));
    };
    let (rv, ty, repr) = match arg {
        Passed::Written(e) => b.expr(e)?,
        Passed::Held(v, t, r) => (RValue::Use(v.clone()), t.clone(), *r),
    };
    if !matches!(cx.ty, Ty::Void | Ty::Any | Ty::Never) && (ty != cx.ty || repr != cx.repr) {
        return Ok(b.convert(rv, ty, repr, &cx.ty, cx.repr));
    }
    Ok((rv, ty, repr))
}

pub fn set_prototype<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let target = cx.call.arguments[0].as_expression().expect("checked prototype target");
    let parent = cx.call.arguments[1].as_expression().expect("checked prototype value");
    let (rv, ty, repr) = b.expr(target)?;
    let target = b.materialise(rv, ty.clone(), repr);
    let target = b.snapshot(target, &ty, repr, b.rest_impure(std::iter::once(Some(parent))));
    let (rv, parent_ty, pr) = b.expr(parent)?;
    let parent = b.materialise(rv, parent_ty.clone(), pr);
    if !ty.is_opt() && matches!(ty.inner(), Ty::Fn(_)) {
        b.set_function_prototype(target.clone(), parent, &parent_ty)?;
    } else if !ty.is_opt() && matches!(ty.inner(), Ty::Dict(_)) {
        b.set_map_prototype(target.clone(), parent, &parent_ty, pr)?;
    } else {
        let (rv, _, _) = b.convert(RValue::Use(target.clone()), ty.clone(), repr, &Ty::Unknown, Repr::F64);
        let unk = b.materialise(rv, Ty::Unknown, Repr::F64);
        let dict_ty = Ty::Dict(Arc::new(Ty::Unknown));
        let (rv, test_ty, tr) = b.instance_value_test(unk.clone(), &Ty::Unknown, &dict_ty)?;
        let is_dict = b.materialise(rv, test_ty, tr);
        let (dict_bb, fn_bb, join_bb) = (b.fresh(), b.fresh(), b.fresh());
        b.terminate(Term::If { cond: is_dict, then: dict_bb, else_: fn_bb });
        b.start(dict_bb);
        let map_rv = b.sum_get(&Ty::Unknown, &dict_ty, unk.clone());
        let map_val = b.into_temp(map_rv, dict_ty, Repr::F64);
        b.set_map_prototype(map_val, parent.clone(), &parent_ty, pr)?;
        b.terminate(Term::Goto(join_bb));
        b.start(fn_bb);
        let (rv, from, r) = b.checked_narrow(
            RValue::Use(unk),
            Ty::Unknown,
            Repr::F64,
            &Ty::Fn(Arc::new(crate::ty::FnTy::any_fn())),
        )?;
        let function = b.materialise(rv, from, r);
        b.set_function_prototype(function, parent, &parent_ty)?;
        b.terminate(Term::Goto(join_bb));
        b.start(join_bb);
    }
    Ok(b.convert(RValue::Use(target), ty, repr, &cx.ty, cx.repr))
}

fn get_prototype_of_arg<'a>(e: &'a Expression<'a>) -> Option<&'a Expression<'a>> {
    let Expression::CallExpression(c) = e.without_parentheses() else { return None };
    let Expression::StaticMemberExpression(m) = c.callee.without_parentheses() else { return None };
    if m.property.name.as_str() != "getPrototypeOf" {
        return None;
    }
    let Expression::Identifier(id) = m.object.without_parentheses() else { return None };
    if id.name.as_str() != "Object" {
        return None;
    }
    c.arguments.first().and_then(|a| a.as_expression())
}

fn clone_single_class<'a>(b: &mut Builder<'a>, src: &Operand, class: &str) -> R<Operand> {
    let fresh = b.into_temp(
        RValue::New { class: class.to_string(), args: Vec::new(), on_stack: false, ctor: false },
        Ty::Class(class.to_string()),
        Repr::F64,
    );
    let (Some(sbase), Some(tbase)) = (src.local(), fresh.local()) else {
        return Ok(fresh);
    };
    let owner = FieldOwner::Class(class.to_string());
    if let Some(fields) = b.a.classes.get(class).map(|ci| ci.fields.clone()) {
        for (idx, f) in fields.iter().enumerate() {
            let join = f
                .may_be_absent()
                .then(|| b.is_present(sbase, &owner, idx as u32))
                .flatten()
                .map(|cond| {
                    let (copy_bb, join_bb) = (b.fresh(), b.fresh());
                    b.terminate(Term::If { cond, then: copy_bb, else_: join_bb });
                    b.start(copy_bb);
                    join_bb
                });
            let load = RValue::Load(Place::Field {
                base: sbase,
                index: idx as u32,
                owner: owner.clone(),
            });
            let v = b.into_temp(load, f.ty.clone(), f.repr);
            let place = Place::Field { base: tbase, index: idx as u32, owner: owner.clone() };
            b.store_into(&place, RValue::Use(v), &f.ty, f.repr);
            if let Some(join_bb) = join {
                b.terminate(Term::Goto(join_bb));
                b.start(join_bb);
            }
        }
    }
    Ok(fresh)
}

fn shallow_clone_value<'a>(
    b: &mut Builder<'a>,
    src: &Operand,
    src_ty: &Ty,
    span: Span,
) -> R<(Operand, Ty)> {
    match src_ty.inner().clone() {
        Ty::Class(class) => {
            let candidates: Vec<String> = b
                .a
                .class_order
                .iter()
                .filter(|c| b.a.instantiated.contains(*c) && crate::infer::Infer::derives_from(b.a, c, &class))
                .cloned()
                .collect();
            if candidates.is_empty() {
                if b.a.classes.contains_key(&class) && !b.a.unbuilt_classes.contains(&class) {
                    let cloned = clone_single_class(b, src, &class)?;
                    return Ok((cloned, Ty::Class(class)));
                }
                return Ok((src.clone(), Ty::Class(class)));
            }
            if candidates.len() == 1 {
                let concrete = &candidates[0];
                let cloned = clone_single_class(b, src, concrete)?;
                let (rv, t, r) = b.convert(
                    RValue::Use(cloned),
                    Ty::Class(concrete.clone()),
                    Repr::F64,
                    &Ty::Class(class.clone()),
                    Repr::F64,
                );
                return Ok((b.materialise(rv, t.clone(), r), t));
            }
            let mut plan = Vec::new();
            for candidate in candidates {
                if let Some(id) = b.a.layout_id(&FieldOwner::Class(candidate.clone())) {
                    plan.push((b.fresh(), id, candidate));
                }
            }
            if plan.is_empty() {
                return Ok((src.clone(), Ty::Class(class)));
            }
            let out_ty = Ty::Class(class);
            let out = b.temp(out_ty.clone(), Repr::F64);
            let (join, default) = (b.fresh(), b.fresh());
            let arms = plan.iter().map(|(bb, id, _)| (Const::Int(i64::from(*id)), *bb)).collect();
            let tag = b.into_temp(RValue::UnionIndex(src.clone()), Ty::Num, Repr::Int);
            b.terminate(Term::Switch { scrutinee: tag, arms, default });
            for (bb, _, candidate) in plan {
                b.start(bb);
                let cloned = clone_single_class(b, src, &candidate)?;
                let (rv, _, _) = b.convert(
                    RValue::Use(cloned),
                    Ty::Class(candidate),
                    Repr::F64,
                    &out_ty,
                    Repr::F64,
                );
                b.emit(StmtKind::Assign(Place::Local(out), rv));
                b.terminate(Term::Goto(join));
            }
            b.start(default);
            b.emit(StmtKind::Assign(Place::Local(out), RValue::Use(src.clone())));
            b.terminate(Term::Goto(join));
            b.start(join);
            Ok((Operand::Copy(Place::Local(out)), out_ty))
        }
        Ty::Shape(shape) => {
            let Some(sbase) = src.local() else {
                return Ok((src.clone(), Ty::Shape(shape)));
            };
            let fields_info = b.a.shapes[shape as usize].fields.clone();
            let mut vals = Vec::with_capacity(fields_info.len());
            let owner = FieldOwner::Shape(shape);
            for (idx, f) in fields_info.iter().enumerate() {
                let load = RValue::Load(Place::Field {
                    base: sbase,
                    index: idx as u32,
                    owner: owner.clone(),
                });
                vals.push(b.into_temp(load, f.ty.clone(), f.repr));
            }
            let made = b.into_temp(
                RValue::Object {
                    shape,
                    fields: vals,
                    present: crate::mir::Presence::default(),
                    spread: Vec::new(),
                    on_stack: false,
                },
                Ty::Shape(shape),
                Repr::F64,
            );
            Ok((made, Ty::Shape(shape)))
        }
        Ty::Dict(v) => {
            let dty = Ty::Dict(Arc::clone(&v));
            let made = b.dict_new(&v, dty.clone());
            let made = b.into_temp(made, dty.clone(), Repr::F64);
            let copy = b.rt_call("ts_map_extend", vec![made.clone(), src.clone()], Ty::Void, Repr::Int);
            b.emit(StmtKind::Eval(copy));
            Ok((made, dty))
        }
        Ty::Sum(_) | Ty::Union(_) => {
            let of = src_ty.inner().clone();
            let (rv, t, r) = b.dispatch_members(
                src.clone(),
                &of,
                Ty::Unknown,
                Repr::F64,
                span,
                |b, member_val, member| {
                    let (cloned, cty) = shallow_clone_value(b, &member_val, &member, span)?;
                    Ok(b.convert(RValue::Use(cloned), cty, Repr::F64, &Ty::Unknown, Repr::F64))
                },
            )?;
            Ok((b.materialise(rv, t.clone(), r), t))
        }
        _ => {
            let dty = Ty::Dict(Arc::new(Ty::Unknown));
            let made = b.dict_new(&Ty::Unknown, dty.clone());
            Ok((b.into_temp(made, dty.clone(), Repr::F64), dty))
        }
    }
}

/// Lower `Object.create(proto, descriptors?)`.
///
/// `Object.create(null)` builds an empty record marked as having no prototype.
/// `Object.create(P)` / `Object.create(P, descriptors)` with `P` laid out as a
/// class constructs an instance with nothing run, plus any non-accessor
/// `{ value }` descriptor fields stored into their slots.
/// `Object.create(Object.getPrototypeOf(x))` shallow-clones `x` preserving its
/// runtime class/shape.
pub fn create<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    if !matches!(cx.ty.inner(), Ty::Dict(_))
        && let Some(class) = b
            .a
            .created_scoped
            .get(&(b.scope, cx.call.node_id()))
            .or_else(|| b.a.created.get(&cx.call.node_id()))
            .cloned()
    {
        let Some(desc_arg) = cx.call.arguments.get(1).and_then(|a| a.as_expression()) else {
            return Ok((RValue::New { class, args: Vec::new(), on_stack: false, ctor: false }, cx.ty, Repr::F64));
        };
        let made = b.into_temp(
            RValue::New { class: class.clone(), args: Vec::new(), on_stack: false, ctor: false },
            cx.ty.clone(),
            Repr::F64,
        );
        let Some(base) = made.local() else {
            return Ok((RValue::Use(made), cx.ty, Repr::F64));
        };
        if let Expression::ObjectExpression(obj) = desc_arg.without_parentheses() {
            for prop in &obj.properties {
                let ObjectPropertyKind::ObjectProperty(p) = prop else { continue };
                let name = if let Some(s) = p.key.static_name() {
                    Some(s.into_owned())
                } else if let PropertyKey::StaticMemberExpression(sm) = &p.key {
                    crate::infer::well_known_symbol(sm).map(str::to_string)
                } else if let Some(expr) = p.key.as_expression() {
                    match b.a.index_plan(b.scope, expr.node_id()) {
                        Some(crate::infer::IndexKey::Named(s)) => Some(s.clone()),
                        _ => None,
                    }
                } else {
                    None
                };
                let field_entry = name.as_deref().and_then(|n| {
                    b.a.classes
                        .get(&class)
                        .and_then(|ci| ci.field(n).map(|(i, f)| (i, f.clone())))
                });
                if let Expression::ObjectExpression(desc_obj) = p.value.without_parentheses() {
                    let val_expr = desc_obj.properties.iter().find_map(|dp| {
                        let ObjectPropertyKind::ObjectProperty(dp) = dp else { return None };
                        (dp.key.static_name().as_deref() == Some("value")).then_some(&dp.value)
                    });
                    if let Some(ve) = val_expr {
                        let (rv, vt, vr) = b.expr(ve)?;
                        if let Some((idx, field)) = field_entry {
                            let (rv, _, _) = b.convert(rv, vt, vr, &field.ty, field.repr);
                            let v = b.materialise(rv, field.ty, field.repr);
                            b.emit(StmtKind::Assign(
                                Place::Field {
                                    base,
                                    index: idx as u32,
                                    owner: FieldOwner::Class(class.clone()),
                                },
                                RValue::Use(v),
                            ));
                        } else {
                            let _ = b.materialise(rv, vt, vr);
                        }
                    }
                } else if let Some((idx, field)) = field_entry {
                    let (rv, dt, dr) = b.expr(&p.value)?;
                    let desc_val = b.materialise(rv, dt.clone(), dr);
                    if let Some((val_rv, vt, vr)) = b.named_field_value(&desc_val, &dt, "value", cx.span)? {
                        let (rv, _, _) = b.convert(val_rv, vt, vr, &field.ty, field.repr);
                        let v = b.materialise(rv, field.ty, field.repr);
                        b.emit(StmtKind::Assign(
                            Place::Field {
                                base,
                                index: idx as u32,
                                owner: FieldOwner::Class(class.clone()),
                            },
                            RValue::Use(v),
                        ));
                    }
                }
            }
        } else {
            let (rv, dt, dr) = b.expr(desc_arg)?;
            let desc_op = b.materialise(rv, dt.clone(), dr);
            if let Ty::Shape(ds) = dt.inner().clone() {
                for df in b.a.shapes[ds as usize].fields.clone() {
                    let Some((idx, field)) = b
                        .a
                        .classes
                        .get(&class)
                        .and_then(|ci| ci.field(&df.name).map(|(i, f)| (i, f.clone())))
                    else {
                        continue;
                    };
                    let Some((entry_rv, entry_ty, entry_r)) =
                        b.named_field_value(&desc_op, &dt, &df.name, cx.span)?
                    else {
                        continue;
                    };
                    let entry_op = b.materialise(entry_rv, entry_ty.clone(), entry_r);
                    if let Some((val_rv, vt, vr)) =
                        b.named_field_value(&entry_op, &entry_ty, "value", cx.span)?
                    {
                        let (rv, _, _) = b.convert(val_rv, vt, vr, &field.ty, field.repr);
                        let v = b.materialise(rv, field.ty, field.repr);
                        b.emit(StmtKind::Assign(
                            Place::Field {
                                base,
                                index: idx as u32,
                                owner: FieldOwner::Class(class.clone()),
                            },
                            RValue::Use(v),
                        ));
                    }
                }
            }
        }
        return Ok((RValue::Use(made), cx.ty, Repr::F64));
    }
    let arg0 = cx.call.arguments.first().and_then(|a| a.as_expression());
    let is_null_proto = arg0.is_some_and(|e| matches!(e.without_parentheses(), Expression::NullLiteral(_)));
    if let Some(x_expr) = arg0.and_then(get_prototype_of_arg) {
        let (xrv, xty, xrepr) = b.expr(x_expr)?;
        let xop = b.materialise(xrv, xty.clone(), xrepr);
        if let Some(arg1) = cx.call.arguments.get(1).and_then(|a| a.as_expression()) {
            let (drv, dt, dr) = b.expr(arg1)?;
            let _ = b.materialise(drv, dt, dr);
        }
        let (cloned, cloned_ty) = shallow_clone_value(b, &xop, &xty, cx.span)?;
        return Ok(b.convert(RValue::Use(cloned), cloned_ty, Repr::F64, &cx.ty, cx.repr));
    }
    let mut proto = None;
    if !is_null_proto {
        if let Some(e) = arg0 {
            let (rv, t, r) = b.expr(e)?;
            let op = b.materialise(rv, t.clone(), r);
            proto = Some((op, t, r));
        }
        for arg in cx.call.arguments.iter().skip(1) {
            if let Some(e) = arg.as_expression() {
                let (rv, t, r) = b.expr(e)?;
                let _ = b.materialise(rv, t, r);
            }
        }
    }
    // A layout made without a prototype, with nothing in it yet.
    if let Ty::Shape(shape) | Ty::Iface(shape) = cx.ty.inner().clone() {
        let fields = b.a.shapes[shape as usize].fields.iter().map(|f| zero_of(&f.ty, f.repr)).collect();
        let made = RValue::Object { shape, fields, present: crate::mir::Presence::default(), spread: Vec::new(), on_stack: false };
        return Ok(b.convert(made, Ty::Shape(shape), Repr::F64, &cx.ty, Repr::F64));
    }
    if let Ty::Class(class) = cx.ty.inner().clone() {
        return Ok((RValue::New { class, args: Vec::new(), on_stack: false, ctor: false }, cx.ty, Repr::F64));
    }
    if matches!(cx.ty.inner(), Ty::Unknown) {
        let dty = Ty::Dict(Arc::new(Ty::Unknown));
        let made = b.dict_new(&Ty::Unknown, dty.clone());
        let made = b.into_temp(made, dty.clone(), Repr::F64);
        if is_null_proto {
            let mark = b.rt_call("ts_map_set_null_proto", vec![made.clone()], Ty::Void, Repr::Int);
            b.emit(StmtKind::Eval(mark));
        } else if let Some((proto_op, proto_ty, proto_r)) = proto {
            b.set_map_prototype(made.clone(), proto_op, &proto_ty, proto_r)?;
        }
        return Ok(b.convert(RValue::Use(made), dty, Repr::F64, &cx.ty, cx.repr));
    }
    let Ty::Dict(value) = cx.ty.inner().clone() else {
        return err(b.file, cx.span, "`Object.create(null)` answers a record");
    };
    let made = b.dict_new(&value, cx.ty.clone());
    let made = b.into_temp(made, cx.ty.clone(), Repr::F64);
    if is_null_proto {
        let mark = b.rt_call("ts_map_set_null_proto", vec![made.clone()], Ty::Void, Repr::Int);
        b.emit(StmtKind::Eval(mark));
    } else if let Some((proto_op, proto_ty, proto_r)) = proto {
        b.set_map_prototype(made.clone(), proto_op, &proto_ty, proto_r)?;
    }
    Ok((RValue::Use(made), cx.ty, Repr::F64))
}

/// Lower `Object.isExtensible(v)`.
///
/// Answers `false` for primitives and `null`/`undefined`, `true` for
/// objects/functions/builtins (since `seal`/`freeze`/`preventExtensions` are
/// compile-time refused here), and a runtime tag check for `unknown`/`any`/`Sum`.
pub fn is_extensible<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let Some(arg) = cx.call.arguments.first().and_then(|a| a.as_expression()) else {
        return Ok(b.convert(RValue::Use(Operand::Const(Const::Bool(false))), Ty::Bool, Repr::Int, &cx.ty, cx.repr));
    };
    let (rv, ty, repr) = b.expr(arg)?;
    let val = b.materialise(rv, ty.clone(), repr);
    let is_prim = |t: &Ty| {
        matches!(
            t,
            Ty::Num
                | Ty::NumSet(_)
                | Ty::Str
                | Ty::StrLit(_)
                | Ty::StrSet(_)
                | Ty::Bool
                | Ty::BoolLit(_)
                | Ty::BigInt
                | Ty::Symbol
                | Ty::UniqueSym(_)
                | Ty::Null
                | Ty::Undef
                | Ty::Void
                | Ty::Never
        )
    };
    let res = if is_prim(ty.inner()) {
        Operand::Const(Const::Bool(false))
    } else if matches!(ty.inner(), Ty::Unknown | Ty::Any | Ty::Sum(_)) {
        let all_prim = match ty.inner() {
            Ty::Sum(u) => b.a.sums[*u as usize].members.iter().all(is_prim),
            _ => false,
        };
        let all_obj = !ty.is_opt()
            && match ty.inner() {
                Ty::Sum(u) => b.a.sums[*u as usize].members.iter().all(|m| !is_prim(m)),
                _ => false,
            };
        if all_prim {
            Operand::Const(Const::Bool(false))
        } else if all_obj {
            Operand::Const(Const::Bool(true))
        } else {
            let out = b.temp(Ty::Bool, Repr::Int);
            let join = b.fresh();
            let absent = b.is_nullish(val.clone(), &ty);
            let (nullish_bb, tagged_bb) = (b.fresh(), b.fresh());
            b.terminate(Term::If { cond: absent, then: nullish_bb, else_: tagged_bb });
            b.start(nullish_bb);
            b.emit(StmtKind::Assign(Place::Local(out), RValue::Use(Operand::Const(Const::Bool(false)))));
            b.terminate(Term::Goto(join));
            b.start(tagged_bb);
            let inner = if *ty.inner() == Ty::Any { Ty::Unknown } else { ty.inner().clone() };
            let prim_tags: Vec<i64> = b
                .a
                .tagged_slots(&inner)
                .into_iter()
                .flatten()
                .filter(|(member, _, _)| is_prim(member))
                .map(|(_, _, slot_tag)| i64::from(slot_tag))
                .collect();
            if prim_tags.is_empty() {
                b.emit(StmtKind::Assign(Place::Local(out), RValue::Use(Operand::Const(Const::Bool(true)))));
                b.terminate(Term::Goto(join));
            } else {
                let tag = b.into_temp(RValue::SumTag(val), Ty::Num, Repr::Int);
                let (prim_bb, obj_bb) = (b.fresh(), b.fresh());
                let arms = prim_tags.into_iter().map(|t| (Const::Int(t), prim_bb)).collect();
                b.terminate(Term::Switch { scrutinee: tag, arms, default: obj_bb });
                b.start(prim_bb);
                b.emit(StmtKind::Assign(Place::Local(out), RValue::Use(Operand::Const(Const::Bool(false)))));
                b.terminate(Term::Goto(join));
                b.start(obj_bb);
                b.emit(StmtKind::Assign(Place::Local(out), RValue::Use(Operand::Const(Const::Bool(true)))));
                b.terminate(Term::Goto(join));
            }
            b.start(join);
            Operand::Copy(Place::Local(out))
        }
    } else if ty.is_opt() {
        let absent = b.is_nullish(val, &ty);
        b.into_temp(RValue::Unary(UnOp::Not, absent), Ty::Bool, Repr::Int)
    } else {
        Operand::Const(Const::Bool(true))
    };
    Ok(b.convert(RValue::Use(res), Ty::Bool, Repr::Int, &cx.ty, cx.repr))
}

/// Extract the defined value from a property descriptor: either its `value`
/// field or, when there is no `value` field and a non-optional zero-arg `get`
/// function is present, the result of calling that getter.
fn descriptor_value<'a>(
    b: &mut Builder<'a>,
    described: &Operand,
    dt: &Ty,
    span: Span,
) -> R<Option<(Operand, Ty, Repr)>> {
    let has_value = matches!(dt.inner(), Ty::Shape(d) | Ty::Iface(d) if b.a.shapes[*d as usize].field("value").is_some());
    let getter_fn = match dt.inner() {
        Ty::Shape(d) | Ty::Iface(d) => b.a.shapes[*d as usize].field("get").and_then(|(_, f)| {
            if !f.optional && !f.ty.is_opt()
                && let Ty::Fn(g) = f.ty.inner()
                && (g.params.is_empty() || g.min_args == 0)
            {
                Some(Arc::clone(g))
            } else {
                None
            }
        }),
        _ => None,
    };
    if !has_value
        && let Some(g) = getter_fn
        && let Some((grv, gt, gr)) = b.named_field_value(described, dt, "get", span)?
    {
        let getter = b.materialise(grv, gt, gr);
        let mut call_args = Vec::new();
        b.pad_closure_args(&mut call_args, &g.params);
        if g.this_param.is_some() {
            call_args.insert(0, Operand::Const(Const::Undef));
        }
        let rv = b.closure_call(Callee::Closure(getter), call_args, 0, g.ret.clone(), Repr::F64);
        let val = b.into_temp(rv, g.ret.clone(), Repr::F64);
        return Ok(Some((val, g.ret.clone(), Repr::F64)));
    }
    if let Some((val_rv, vt, vr)) = b.named_field_value(described, dt, "value", span)? {
        let val = b.materialise(val_rv, vt.clone(), vr);
        return Ok(Some((val, vt, vr)));
    }
    Ok(None)
}

fn symbol_to_prop_key(b: &mut Builder<'_>, sym: Operand) -> Operand {
    let pkey = b.rt_call("ts_symbol_prop_key", vec![sym.clone()], Ty::Str.opt(), Repr::F64);
    let pkey = b.into_temp(pkey, Ty::Str.opt(), Repr::F64);
    let has = b.into_temp(
        RValue::Binary(BinOp::Ne, pkey.clone(), Operand::Const(Const::Undef)),
        Ty::Bool,
        Repr::Int,
    );
    let out = b.temp(Ty::Str, Repr::F64);
    let (hit, miss, join) = (b.fresh(), b.fresh(), b.fresh());
    b.terminate(Term::If { cond: has, then: hit, else_: miss });
    b.start(hit);
    let (s_rv, _, _) = b.convert(RValue::Use(pkey), Ty::Str.opt(), Repr::F64, &Ty::Str, Repr::F64);
    b.emit(StmtKind::Assign(Place::Local(out), s_rv));
    b.terminate(Term::Goto(join));
    b.start(miss);
    let fallback = b.rt_call("ts_symbol_to_string", vec![sym], Ty::Str, Repr::F64);
    b.emit(StmtKind::Assign(Place::Local(out), fallback));
    b.terminate(Term::Goto(join));
    b.start(join);
    Operand::Copy(Place::Local(out))
}

fn descriptor_value_dynamic<'a>(
    b: &mut Builder<'a>,
    desc: &Operand,
    dt: &Ty,
    span: Span,
) -> R<Option<(Operand, Ty, Repr)>> {
    if let Ty::Shape(d) | Ty::Iface(d) = dt.inner() {
        let shape = b.a.shapes[*d as usize].clone();
        if let Some((_, gf)) = shape.field("get")
            && (gf.optional || gf.ty.is_opt())
            && let Ty::Fn(g) = gf.ty.inner()
            && (g.params.is_empty() || g.min_args == 0)
            && shape.field("value").is_some()
        {
            let g = Arc::clone(g);
            if let Some((grv, gt, gr)) = b.named_field_value(desc, dt, "get", span)? {
                let gop = b.materialise(grv, gt.clone(), gr);
                let is_nil = b.is_nullish(gop.clone(), &gt);
                let has_get = b.into_temp(
                    RValue::Unary(UnOp::Not, is_nil),
                    Ty::Bool,
                    Repr::Int,
                );
                let out = b.temp(Ty::Unknown, Repr::F64);
                let (get_bb, val_bb, join_bb) = (b.fresh(), b.fresh(), b.fresh());
                b.terminate(Term::If { cond: has_get, then: get_bb, else_: val_bb });
                b.start(get_bb);
                let (getter, _) = if gt.is_opt() {
                    b.payload_of(gop, &gt, gr)
                } else {
                    (gop, gr)
                };
                let mut call_args = Vec::new();
                b.pad_closure_args(&mut call_args, &g.params);
                if g.this_param.is_some() {
                    call_args.insert(0, Operand::Const(Const::Undef));
                }
                let rv = b.closure_call(Callee::Closure(getter), call_args, 0, g.ret.clone(), Repr::F64);
                let (crv, _, _) = b.convert(rv, g.ret.clone(), Repr::F64, &Ty::Unknown, Repr::F64);
                b.emit(StmtKind::Assign(Place::Local(out), crv));
                b.terminate(Term::Goto(join_bb));
                b.start(val_bb);
                if let Some((vrv, vt, vr)) = b.named_field_value(desc, dt, "value", span)? {
                    let (crv, _, _) = b.convert(vrv, vt, vr, &Ty::Unknown, Repr::F64);
                    b.emit(StmtKind::Assign(Place::Local(out), crv));
                } else {
                    let (urv, _, _) = b.convert(
                        RValue::Use(Operand::Const(Const::Undef)),
                        Ty::Undef,
                        Repr::F64,
                        &Ty::Unknown,
                        Repr::F64,
                    );
                    b.emit(StmtKind::Assign(Place::Local(out), urv));
                }
                b.terminate(Term::Goto(join_bb));
                b.start(join_bb);
                return Ok(Some((Operand::Copy(Place::Local(out)), Ty::Unknown, Repr::F64)));
            }
        }
        return descriptor_value(b, desc, dt, span);
    }
    if matches!(dt.inner(), Ty::Unknown | Ty::Any | Ty::Dict(_)) {
        let val_key = Operand::Const(Const::Str(b.intern("value")));
        let rv = if let Ty::Dict(dv) = dt.inner() {
            let dv = (**dv).clone();
            let want = dv.clone().opt();
            let got = b.dict_get(desc.clone(), val_key, &dv, want.clone(), Repr::F64);
            let (crv, _, _) = b.convert(got, want, Repr::F64, &Ty::Unknown, Repr::F64);
            crv
        } else {
            let getter = b.property_getter(dt)?;
            b.user_call(
                getter,
                vec![desc.clone(), val_key, Operand::Const(Const::Int(1))],
                Ty::Unknown,
                Repr::F64,
            )
        };
        let val = b.into_temp(rv, Ty::Unknown, Repr::F64);
        return Ok(Some((val, Ty::Unknown, Repr::F64)));
    }
    Ok(None)
}

#[expect(clippy::too_many_arguments)]
fn apply_defined_property<'a>(
    b: &mut Builder<'a>,
    target: &Operand,
    tty: &Ty,
    tr: Repr,
    key: Operand,
    static_name: Option<&str>,
    val: Operand,
    vt: Ty,
    vr: Repr,
    enumerable: Operand,
) -> R<()> {
    match tty.inner().clone() {
        Ty::Dict(v) => {
            let (crv, ct, cr) = b.convert(RValue::Use(val), vt, vr, &v, Repr::F64);
            let stored = b.materialise(crv, ct, cr);
            b.dict_set(target.clone(), key, stored);
        }
        Ty::Fn(_) => {
            let (crv, ct, cr) = b.convert(RValue::Use(val), vt, vr, &Ty::Unknown, Repr::F64);
            let val_unk = b.materialise(crv, ct, cr);
            let call = b.rt_call(
                "ts_fn_define_prop",
                vec![
                    target.clone(),
                    key,
                    val_unk,
                    Operand::Const(Const::ElemOps(Ty::Unknown)),
                    enumerable,
                ],
                Ty::Void,
                Repr::Int,
            );
            b.emit(StmtKind::Eval(call));
        }
        Ty::Class(cname) => {
            if let Some(name) = static_name
                && let Some((idx, f)) = b
                    .a
                    .classes
                    .get(&cname)
                    .and_then(|ci| ci.field(name).map(|(i, f)| (i, f.clone())))
                && let Some(base) = target.local()
            {
                let (crv, _, _) = b.convert(RValue::Use(val), vt, vr, &f.ty, f.repr);
                let place = Place::Field { base, index: idx as u32, owner: FieldOwner::Class(cname) };
                b.store_into(&place, crv, &f.ty, f.repr);
            } else {
                let (crv, ct, cr) = b.convert(RValue::Use(val), vt, vr, &Ty::Unknown, Repr::F64);
                let val_unk = b.materialise(crv, ct, cr);
                let call = b.rt_call(
                    "ts_error_set_prop",
                    vec![target.clone(), key, val_unk],
                    Ty::Void,
                    Repr::Int,
                );
                b.emit(StmtKind::Eval(call));
            }
        }
        Ty::Unknown | Ty::Any | Ty::Sum(_) => {
            let (trv, _, _) = b.convert(RValue::Use(target.clone()), tty.clone(), tr, &Ty::Unknown, Repr::F64);
            let target_unk = b.materialise(trv, Ty::Unknown, Repr::F64);
            let (vrv, _, _) = b.convert(RValue::Use(val), vt, vr, &Ty::Unknown, Repr::F64);
            let val_unk = b.materialise(vrv, Ty::Unknown, Repr::F64);
            let setter = b.unknown_setter()?;
            let call = b.user_call(setter, vec![target_unk, key, val_unk], Ty::Void, Repr::Int);
            b.emit(StmtKind::Eval(call));
        }
        _ => {}
    }
    Ok(())
}

/// `Object.defineProperties(target, descriptors)`.
///
/// Evaluates both arguments, applies any `{ value }` or `{ get }` entries onto
/// `Dict`, `Fn`, `Class`, `Unknown`, or matching `Shape` fields, and returns
/// `target`.
pub fn define_properties<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let [Some(target_expr), Some(props_expr)] =
        [0, 1].map(|i| cx.call.arguments.get(i).and_then(|a| a.as_expression()))
    else {
        return err(b.file, cx.span, "`Object.defineProperties` takes an object and a descriptor map");
    };
    let (trv, tty, tr) = b.expr(target_expr)?;
    let target = b.materialise(trv, tty.clone(), tr);
    let target = b.snapshot(target, &tty, tr, b.rest_impure(std::iter::once(Some(props_expr))));
    let (prv, pty, pr) = b.expr(props_expr)?;
    let props = b.materialise(prv, pty.clone(), pr);
    let tty = if let Ty::Dict(v) = tty.inner()
        && **v == Ty::Never
    {
        let adopt = b.rt_call(
            "ts_map_adopt_values",
            vec![target.clone(), elem_ops_operand(&Ty::Unknown)],
            Ty::Void,
            Repr::Int,
        );
        b.emit(StmtKind::Eval(adopt));
        Ty::Dict(Arc::new(Ty::Unknown))
    } else {
        tty
    };
    if let Ty::Shape(ps) | Ty::Iface(ps) = pty.inner().clone() {
        let pfields = b.a.shapes[ps as usize].fields.clone();
        for pf in pfields {
            let Some((drv, dty, dr)) = b.named_field_value(&props, &pty, &pf.name, cx.span)? else {
                continue;
            };
            let desc = b.materialise(drv, dty.clone(), dr);
            let Some((val, vt, vr)) = descriptor_value_dynamic(b, &desc, &dty, cx.span)? else {
                continue;
            };
            let enumerable = match b.named_field_value(&desc, &dty, "enumerable", cx.span)? {
                Some((erv, et, er)) => {
                    let e_op = b.materialise(erv, et.clone(), er);
                    b.truthy(e_op, &et)
                }
                None => Operand::Const(Const::Bool(false)),
            };
            let key = Operand::Const(Const::Str(b.intern(&pf.name)));
            apply_defined_property(
                b,
                &target,
                &tty,
                tr,
                key,
                Some(&pf.name),
                val,
                vt,
                vr,
                enumerable,
            )?;
        }
    } else if let Ty::Dict(dv) = pty.inner().clone() {
        let dv = (*dv).clone();
        let keys = b.rt_call(
            "ts_record_keys",
            vec![props.clone()],
            Ty::Array(Arc::new(Ty::Str)),
            Repr::F64,
        );
        let keys = b.into_temp(keys, Ty::Array(Arc::new(Ty::Str)), Repr::F64);
        let kbase = keys.local().expect("keys local");
        let desc_opt = dv.clone().opt();
        b.each_index(&keys, |b, idx| {
            let key = b.into_temp(
                RValue::Load(Place::Index { base: kbase, index: Box::new(idx) }),
                Ty::Str,
                Repr::F64,
            );
            let got = b.dict_get(props.clone(), key.clone(), &dv, desc_opt.clone(), Repr::F64);
            let desc_raw = b.into_temp(got, desc_opt.clone(), Repr::F64);
            let absent = b.is_nullish(desc_raw.clone(), &desc_opt);
            let (apply_bb, next_bb) = (b.fresh(), b.fresh());
            b.terminate(Term::If { cond: absent, then: next_bb, else_: apply_bb });
            b.start(apply_bb);
            let (desc, _) = if desc_opt.is_opt() {
                b.payload_of(desc_raw, &desc_opt, Repr::F64)
            } else {
                (desc_raw, Repr::F64)
            };
            if let Some((val, vt, vr)) = descriptor_value_dynamic(b, &desc, &dv, cx.span)? {
                let enumerable = if matches!(dv.inner(), Ty::Shape(_) | Ty::Iface(_)) {
                    match b.named_field_value(&desc, &dv, "enumerable", cx.span)? {
                        Some((erv, et, er)) => {
                            let e_op = b.materialise(erv, et.clone(), er);
                            b.truthy(e_op, &et)
                        }
                        None => Operand::Const(Const::Bool(false)),
                    }
                } else {
                    Operand::Const(Const::Bool(true))
                };
                apply_defined_property(b, &target, &tty, tr, key, None, val, vt, vr, enumerable)?;
            }
            b.terminate(Term::Goto(next_bb));
            b.start(next_bb);
            Ok(())
        })?;
    }
    Ok(b.convert(RValue::Use(target), tty, tr, &cx.ty, cx.repr))
}

/// `Object.defineProperty` over properties whose type names one value.
///
/// The arguments are evaluated for what they do and the object is answered,
/// the property already holding what any descriptor could define it as.
pub fn define_property<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    if let Some(defined) = define_function_getter(b, &cx)? {
        return Ok(defined);
    }
    if let Some(defined) = define_function_meta(b, &cx)? {
        return Ok(defined);
    }
    if let Some(defined) = define_error_property(b, &cx)? {
        return Ok(defined);
    }
    if let Some(defined) = define_dict_property(b, &cx)? {
        return Ok(defined);
    }
    if let Some(defined) = define_open_object_property(b, &cx)? {
        return Ok(defined);
    }
    if let Some(defined) = define_strset_field_property(b, &cx)? {
        return Ok(defined);
    }
    let mut target = None;
    for arg in &cx.call.arguments {
        let Some(e) = arg.as_expression() else {
            return err(b.file, cx.span, "`Object.defineProperty` takes no spread");
        };
        let (rv, ty, repr) = b.expr(e)?;
        let v = b.materialise(rv, ty.clone(), repr);
        if target.is_none() {
            target = Some((v, ty, repr));
        }
    }
    let Some((v, ty, repr)) = target else {
        return err(b.file, cx.span, "`Object.defineProperty` takes an object");
    };
    Ok((RValue::Use(v), ty, repr))
}

/// `Object.defineProperty(target, key, { value })` on classes (including
/// `Error`, subclasses, and classes with memoized own-property getter
/// overrides), discriminated unions, and functions: stores declared fields
/// directly, extra/symbol properties on classes/unions via `ts_error_set_prop`,
/// and function properties via `ts_function_property_set`.
fn define_error_property<'a>(b: &mut Builder<'a>, cx: &Cx<'a>) -> R<Option<(RValue, Ty, Repr)>> {
    let [Some(target_expr), Some(key_expr), Some(desc_expr)] =
        [0, 1, 2].map(|i| cx.call.arguments.get(i).and_then(|a| a.as_expression()))
    else {
        return Ok(None);
    };
    let target_ty = b.node_ty(target_expr.node_id());
    if !matches!(target_ty.inner(), Ty::Class(_) | Ty::Union(_) | Ty::Fn(_)) {
        return Ok(None);
    }
    let (rv, ty, repr) = b.expr(target_expr)?;
    let target = b.materialise(rv, ty.clone(), repr);
    let target = b.snapshot(
        target,
        &ty,
        repr,
        b.rest_impure([Some(key_expr), Some(desc_expr)].into_iter()),
    );
    let static_name = crate::infer::written_name(key_expr).or_else(|| match b.node_ty(key_expr.node_id()).inner() {
        Ty::StrLit(s) | Ty::UniqueSym(s) => Some(s.clone()),
        _ => None,
    });
    let (krv, kt, kr) = b.expr(key_expr)?;
    let key_raw = b.materialise(krv, kt.clone(), kr);
    let key_str = match kt.inner() {
        Ty::UniqueSym(s) => Operand::Const(Const::Str(b.intern(s))),
        Ty::Symbol => symbol_to_prop_key(b, key_raw),
        _ => b.to_string_op(key_raw, &kt, kr, key_expr.span())?,
    };
    let key_str = b.snapshot(key_str, &Ty::Str, Repr::F64, b.rest_impure(std::iter::once(Some(desc_expr))));
    let (drv, dt, dr) = b.expr(desc_expr)?;
    let described = b.materialise(drv, dt.clone(), dr);
    if let Some((val, vt, vr)) = descriptor_value_dynamic(b, &described, &dt, cx.span)? {
        match target_ty.inner().clone() {
            Ty::Class(cname) => {
                if let Some(ref name) = static_name
                    && let Some((idx, f)) = b
                        .a
                        .classes
                        .get(&cname)
                        .and_then(|ci| ci.field(name).map(|(i, f)| (i, f.clone())))
                    && let Some(base) = target.local()
                {
                    let (crv, _, _) = b.convert(RValue::Use(val), vt, vr, &f.ty, f.repr);
                    let place = Place::Field { base, index: idx as u32, owner: FieldOwner::Class(cname) };
                    b.store_into(&place, crv, &f.ty, f.repr);
                } else {
                    let (crv, ct, cr) = b.convert(RValue::Use(val), vt, vr, &Ty::Unknown, Repr::F64);
                    let val_unk = b.materialise(crv, ct, cr);
                    let call = b.rt_call(
                        "ts_error_set_prop",
                        vec![target.clone(), key_str, val_unk],
                        Ty::Void,
                        Repr::Int,
                    );
                    b.emit(StmtKind::Eval(call));
                }
            }
            Ty::Union(_) => {
                let (crv, ct, cr) = b.convert(RValue::Use(val), vt, vr, &Ty::Unknown, Repr::F64);
                let val_unk = b.materialise(crv, ct, cr);
                let call = b.rt_call(
                    "ts_error_set_prop",
                    vec![target.clone(), key_str, val_unk],
                    Ty::Void,
                    Repr::Int,
                );
                b.emit(StmtKind::Eval(call));
            }
            Ty::Fn(_) => {
                let (crv, ct, cr) = b.convert(RValue::Use(val), vt, vr, &Ty::Unknown, Repr::F64);
                let val_unk = b.materialise(crv, ct, cr);
                let call = b.rt_call(
                    "ts_function_property_set",
                    vec![
                        target.clone(),
                        key_str,
                        val_unk,
                        Operand::Const(Const::ElemOps(Ty::Unknown)),
                    ],
                    Ty::Void,
                    Repr::Int,
                );
                b.emit(StmtKind::Eval(call));
            }
            _ => {}
        }
    }
    Ok(Some(b.convert(RValue::Use(target), ty, repr, &cx.ty, cx.repr)))
}

/// `Object.defineProperty(fn, "length" | "name", { value, ... })`:
/// stores a non-enumerable (unless `enumerable: true`) override on the closure's
/// own property map, consulted by `ts_fn_length` / `ts_fn_name`.
fn define_function_meta<'a>(b: &mut Builder<'a>, cx: &Cx<'a>) -> R<Option<(RValue, Ty, Repr)>> {
    let [Some(function), Some(key), Some(descriptor)] =
        [0, 1, 2].map(|i| cx.call.arguments.get(i).and_then(|a| a.as_expression()))
    else {
        return Ok(None);
    };
    if !matches!(b.node_ty(function.node_id()).inner(), Ty::Fn(_)) {
        return Ok(None);
    }
    let Some(name) = crate::infer::written_name(key)
        .or_else(|| match b.a.index_plan(b.scope, key.node_id()) {
            Some(crate::infer::IndexKey::Named(s)) => Some(s.clone()),
            _ => None,
        })
        .or_else(|| match b.node_ty(key.node_id()).inner() {
            Ty::StrLit(s) => Some(s.clone()),
            _ => None,
        })
    else {
        return Ok(None);
    };
    if !matches!(name.as_str(), "length" | "name") {
        return Ok(None);
    }
    let desc_ty = b.node_ty(descriptor.node_id());
    if !matches!(desc_ty.inner(), Ty::Shape(d) if b.a.shapes[*d as usize].field("value").is_some()) {
        return Ok(None);
    }
    let (rv, ty, repr) = b.expr(function)?;
    let target = b.materialise(rv, ty.clone(), repr);
    let target = b.snapshot(
        target,
        &ty,
        repr,
        b.rest_impure([Some(key), Some(descriptor)].into_iter()),
    );
    let (krv, kt, kr) = b.expr(key)?;
    b.materialise(krv, kt, kr);
    let (rv, dt, dr) = b.expr(descriptor)?;
    let described = b.materialise(rv, dt.clone(), dr);
    let Some((val_rv, vt, vr)) = b.named_field_value(&described, &dt, "value", cx.span)? else {
        return Ok(None);
    };
    let want = if name == "length" { Ty::Num } else { Ty::Str };
    let (val_rv, vt, vr) = b.convert(val_rv, vt, vr, &want, Repr::F64);
    let (val_rv, vt, vr) = b.convert(val_rv, vt, vr, &Ty::Unknown, Repr::F64);
    let val = b.materialise(val_rv, vt, vr);
    let enumerable = match b.named_field_value(&described, &dt, "enumerable", cx.span)? {
        Some((erv, et, er)) => {
            let (erv, _, _) = b.convert(erv, et, er, &Ty::Bool, Repr::Int);
            b.materialise(erv, Ty::Bool, Repr::Int)
        }
        None => Operand::Const(Const::Bool(false)),
    };
    let key_op = Operand::Const(Const::Str(b.intern(&name)));
    let call = b.rt_call(
        "ts_fn_define_prop",
        vec![target.clone(), key_op, val, Operand::Const(Const::ElemOps(Ty::Unknown)), enumerable],
        Ty::Void,
        Repr::Int,
    );
    b.emit(StmtKind::Eval(call));
    Ok(Some(b.convert(RValue::Use(target), ty, repr, &cx.ty, cx.repr)))
}

/// `Object.defineProperty(dict, key, { value, writable: true, enumerable: true,
/// configurable: true })` over a record lowers to a plain `dict_set_key_at`
/// (handling string, number, and symbol keys).
fn define_dict_property<'a>(b: &mut Builder<'a>, cx: &Cx<'a>) -> R<Option<(RValue, Ty, Repr)>> {
    let [Some(target_expr), Some(key_expr), Some(desc_expr)] =
        [0, 1, 2].map(|i| cx.call.arguments.get(i).and_then(|a| a.as_expression()))
    else {
        return Ok(None);
    };
    let target_ty = b.node_ty(target_expr.node_id());
    let Ty::Dict(val_ty) = target_ty.inner().clone() else {
        return Ok(None);
    };
    let (rv, ty, repr) = b.expr(target_expr)?;
    let target = b.materialise(rv, ty.clone(), repr);
    let target = b.snapshot(
        target,
        &ty,
        repr,
        b.rest_impure([Some(key_expr), Some(desc_expr)].into_iter()),
    );
    let key = b.dict_key_of(key_expr)?;
    let key = b.snapshot_dict_key(key, b.rest_impure(std::iter::once(Some(desc_expr))));
    let (rv, dt, dr) = b.expr(desc_expr)?;
    let described = b.materialise(rv, dt.clone(), dr);
    if let Some((val, vt, vr)) = descriptor_value(b, &described, &dt, cx.span)? {
        let (val_rv, vt, vr) = b.convert(RValue::Use(val), vt, vr, &val_ty, Repr::F64);
        let val = b.materialise(val_rv, vt, vr);
        b.dict_set_key_at(target.clone(), key, val, &val_ty, cx.span)?;
    }
    Ok(Some(b.convert(RValue::Use(target), ty, repr, &cx.ty, cx.repr)))
}

/// `Object.defineProperty(self, key, { value | get, ... })` where `self` is an
/// open `object`, `Array`, or `Sum` of `Array | Dict | ...`: dispatches by the
/// target's runtime tag.
fn define_open_object_property<'a>(b: &mut Builder<'a>, cx: &Cx<'a>) -> R<Option<(RValue, Ty, Repr)>> {
    let [Some(target_expr), Some(key_expr), Some(desc_expr)] =
        [0, 1, 2].map(|i| cx.call.arguments.get(i).and_then(|a| a.as_expression()))
    else {
        return Ok(None);
    };
    let target_ty = b.node_ty(target_expr.node_id());
    if !matches!(target_ty.inner(), Ty::Unknown | Ty::Any | Ty::Sum(_) | Ty::Array(_)) {
        return Ok(None);
    }
    let desc_ty = b.node_ty(desc_expr.node_id());
    if !matches!(desc_ty.inner(), Ty::Shape(d) | Ty::Iface(d) if b.a.shapes[*d as usize].field("value").is_some() || b.a.shapes[*d as usize].field("get").is_some()) {
        return Ok(None);
    }
    let (rv, ty, repr) = b.expr(target_expr)?;
    let target = b.materialise(rv, ty.clone(), repr);
    let target = b.snapshot(
        target,
        &ty,
        repr,
        b.rest_impure([Some(key_expr), Some(desc_expr)].into_iter()),
    );
    let key = b.dict_key_of(key_expr)?;
    let key = b.snapshot_dict_key(key, b.rest_impure(std::iter::once(Some(desc_expr))));
    let (rv, dt, dr) = b.expr(desc_expr)?;
    let described = b.materialise(rv, dt.clone(), dr);
    let Some((val_op, vt, vr)) = descriptor_value(b, &described, &dt, cx.span)? else {
        return Ok(Some(b.convert(RValue::Use(target), ty, repr, &cx.ty, cx.repr)));
    };
    let (val_rv, ut, ur) = b.convert(RValue::Use(val_op), vt, vr, &Ty::Unknown, Repr::F64);
    let val_unk = b.materialise(val_rv, ut, ur);
    if let Ty::Array(elem) = ty.inner().clone() {
        if !matches!(elem.inner(), Ty::Never) {
            let _ = b.dispatch_dict_key(
                key,
                Ty::Void,
                Repr::Int,
                cx.span,
                |b, str_key| {
                    let idx_rv = b.rt_call("ts_array_key_index", vec![str_key], Ty::Num, Repr::Int);
                    let idx = b.into_temp(idx_rv, Ty::Num, Repr::Int);
                    let valid = b.into_temp(
                        RValue::Binary(BinOp::Ge, idx.clone(), Operand::Const(Const::Int(0))),
                        Ty::Bool,
                        Repr::Int,
                    );
                    let (store_bb, skip_bb) = (b.fresh(), b.fresh());
                    b.terminate(Term::If { cond: valid, then: store_bb, else_: skip_bb });
                    b.start(store_bb);
                    let call = b.rt_call(
                        "ts_array_store_unknown",
                        vec![target.clone(), idx, val_unk.clone()],
                        Ty::Void,
                        Repr::Int,
                    );
                    b.emit(StmtKind::Eval(call));
                    b.terminate(Term::Goto(skip_bb));
                    b.start(skip_bb);
                    Ok((RValue::Use(Operand::Const(Const::Undef)), Ty::Void, Repr::Int))
                },
                |_, _| Ok((RValue::Use(Operand::Const(Const::Undef)), Ty::Void, Repr::Int)),
            )?;
        }
        return Ok(Some(b.convert(RValue::Use(target), ty, repr, &cx.ty, cx.repr)));
    }
    let of = ty.inner().clone();
    if matches!(of, Ty::Unknown | Ty::Any) {
        let nullish = b.is_nullish(target.clone(), &Ty::Unknown);
        let (bad, ok) = (b.fresh(), b.fresh());
        b.terminate(Term::If { cond: nullish, then: bad, else_: ok });
        b.start(bad);
        let throws = b.rt_call("ts_keys_of_nothing", vec![], Ty::Array(Arc::new(Ty::Str)), Repr::F64);
        b.emit(StmtKind::Eval(throws));
        b.terminate(Term::Unreachable);
        b.start(ok);
    }
    let whole = target.clone();
    let (rv, _, _) = b.dispatch_members(target.clone(), &of, Ty::Void, Repr::Int, cx.span, |b, member_val, member| {
        match member.inner().clone() {
            Ty::Dict(v) => {
                let stored = if matches!(v.inner(), Ty::Unknown | Ty::Any) {
                    val_unk.clone()
                } else {
                    let (crv, ct, cr) = b.convert(RValue::Use(val_unk.clone()), Ty::Unknown, Repr::F64, &v, Repr::F64);
                    b.materialise(crv, ct, cr)
                };
                b.dict_set_key_at(member_val, key.clone(), stored, &v, cx.span)?;
            }
            Ty::Array(elem) if !matches!(elem.inner(), Ty::Never) => {
                let _ = b.dispatch_dict_key(
                    key.clone(),
                    Ty::Void,
                    Repr::Int,
                    cx.span,
                    |b, str_key| {
                        let idx_rv = b.rt_call("ts_array_key_index", vec![str_key], Ty::Num, Repr::Int);
                        let idx = b.into_temp(idx_rv, Ty::Num, Repr::Int);
                        let valid = b.into_temp(
                            RValue::Binary(BinOp::Ge, idx.clone(), Operand::Const(Const::Int(0))),
                            Ty::Bool,
                            Repr::Int,
                        );
                        let (store_bb, skip_bb) = (b.fresh(), b.fresh());
                        b.terminate(Term::If { cond: valid, then: store_bb, else_: skip_bb });
                        b.start(store_bb);
                        let call = b.rt_call(
                            "ts_array_store_unknown",
                            vec![member_val.clone(), idx, val_unk.clone()],
                            Ty::Void,
                            Repr::Int,
                        );
                        b.emit(StmtKind::Eval(call));
                        b.terminate(Term::Goto(skip_bb));
                        b.start(skip_bb);
                        Ok((RValue::Use(Operand::Const(Const::Undef)), Ty::Void, Repr::Int))
                    },
                    |_, _| Ok((RValue::Use(Operand::Const(Const::Undef)), Ty::Void, Repr::Int)),
                )?;
            }
            Ty::Fn(_) => {
                let _ = b.dispatch_dict_key(
                    key.clone(),
                    Ty::Void,
                    Repr::Int,
                    cx.span,
                    |b, str_key| {
                        let call = b.rt_call(
                            "ts_fn_define_prop",
                            vec![
                                member_val.clone(),
                                str_key,
                                val_unk.clone(),
                                Operand::Const(Const::ElemOps(Ty::Unknown)),
                                Operand::Const(Const::Bool(true)),
                            ],
                            Ty::Void,
                            Repr::Int,
                        );
                        b.emit(StmtKind::Eval(call));
                        Ok((RValue::Use(Operand::Const(Const::Undef)), Ty::Void, Repr::Int))
                    },
                    |_, _| Ok((RValue::Use(Operand::Const(Const::Undef)), Ty::Void, Repr::Int)),
                )?;
            }
            Ty::Described => {
                let cell = if matches!(of, Ty::Unknown | Ty::Any) {
                    whole.clone()
                } else {
                    let (crv, ct, cr) = b.convert(RValue::Use(whole.clone()), of.clone(), Repr::F64, &Ty::Unknown, Repr::F64);
                    b.materialise(crv, ct, cr)
                };
                let tag = b.desc_tag(&Ty::Unknown);
                let desc_join = b.fresh();
                // 1. All functions in one O(1) DescIs(Word("function")) arm.
                let is_fn = b.into_temp(
                    RValue::DescIs {
                        value: cell.clone(),
                        ask: crate::mir::DescAsk::Word("function"),
                        tag,
                    },
                    Ty::Bool,
                    Repr::Int,
                );
                let (fn_bb, after_fn) = (b.fresh(), b.fresh());
                b.terminate(Term::If { cond: is_fn, then: fn_bb, else_: after_fn });
                b.start(fn_bb);
                let any_fn = Ty::Fn(Arc::new(crate::ty::FnTy::any_fn()));
                let fn_obj = b.into_temp(
                    RValue::SumGet {
                        value: cell.clone(),
                        ty: any_fn.clone(),
                        slot: crate::ty::SumSlot::Desc,
                    },
                    any_fn,
                    Repr::F64,
                );
                let _ = b.dispatch_dict_key(
                    key.clone(),
                    Ty::Void,
                    Repr::Int,
                    cx.span,
                    |b, str_key| {
                        let call = b.rt_call(
                            "ts_fn_define_prop",
                            vec![
                                fn_obj.clone(),
                                str_key,
                                val_unk.clone(),
                                Operand::Const(Const::ElemOps(Ty::Unknown)),
                                Operand::Const(Const::Bool(true)),
                            ],
                            Ty::Void,
                            Repr::Int,
                        );
                        b.emit(StmtKind::Eval(call));
                        Ok((RValue::Use(Operand::Const(Const::Undef)), Ty::Void, Repr::Int))
                    },
                    |_, _| Ok((RValue::Use(Operand::Const(Const::Undef)), Ty::Void, Repr::Int)),
                )?;
                b.terminate(Term::Goto(desc_join));
                b.start(after_fn);

                // 2. All Error classes/subclasses in one O(1) DescIs(Class("Error")) arm.
                let err_ty = if b.a.classes.contains_key("Error") {
                    Some(Ty::Class("Error".to_string()))
                } else {
                    b.a.classes
                        .keys()
                        .find(|c| crate::infer::Infer::derives_from(b.a, c, "Error"))
                        .map(|c| Ty::Class(c.clone()))
                };
                if let Some(err_ty) = err_ty {
                    let is_err = b.into_temp(
                        RValue::DescIs {
                            value: cell.clone(),
                            ask: crate::mir::DescAsk::Class("Error".to_string()),
                            tag,
                        },
                        Ty::Bool,
                        Repr::Int,
                    );
                    let (err_bb, after_err) = (b.fresh(), b.fresh());
                    b.terminate(Term::If { cond: is_err, then: err_bb, else_: after_err });
                    b.start(err_bb);
                    let err_obj = b.into_temp(
                        RValue::SumGet {
                            value: cell,
                            ty: err_ty.clone(),
                            slot: crate::ty::SumSlot::Desc,
                        },
                        err_ty,
                        Repr::F64,
                    );
                    let _ = b.dispatch_dict_key(
                        key.clone(),
                        Ty::Void,
                        Repr::Int,
                        cx.span,
                        |b, str_key| {
                            let call = b.rt_call(
                                "ts_error_set_prop",
                                vec![err_obj.clone(), str_key, val_unk.clone()],
                                Ty::Void,
                                Repr::Int,
                            );
                            b.emit(StmtKind::Eval(call));
                            Ok((RValue::Use(Operand::Const(Const::Undef)), Ty::Void, Repr::Int))
                        },
                        |_, _| Ok((RValue::Use(Operand::Const(Const::Undef)), Ty::Void, Repr::Int)),
                    )?;
                    b.terminate(Term::Goto(desc_join));
                    b.start(after_err);
                }
                b.terminate(Term::Goto(desc_join));
                b.start(desc_join);
            }
            _ => {}
        }
        Ok((RValue::Use(Operand::Const(Const::Undef)), Ty::Void, Repr::Int))
    })?;
    b.emit(StmtKind::Eval(rv));
    Ok(Some(b.convert(RValue::Use(target), ty, repr, &cx.ty, cx.repr)))
}

/// `Object.defineProperty(this, slot, desc)` where `slot` is a `StrSet` (or
/// `StrLit`) of declared optional fields on `Shape`/`Iface`: lowers to a
/// string-switch field store (storing `desc.value` when present, or `undefined`
/// when `desc` omits `value`).
fn define_strset_field_property<'a>(b: &mut Builder<'a>, cx: &Cx<'a>) -> R<Option<(RValue, Ty, Repr)>> {
    let [Some(target_expr), Some(key_expr), Some(desc_expr)] =
        [0, 1, 2].map(|i| cx.call.arguments.get(i).and_then(|a| a.as_expression()))
    else {
        return Ok(None);
    };
    let target_ty = b.node_ty(target_expr.node_id());
    let shape_idx = match target_ty.inner() {
        Ty::Shape(i) | Ty::Iface(i) => *i,
        _ => return Ok(None),
    };
    let key_ty = b.node_ty(key_expr.node_id());
    let names: Vec<String> = match key_ty.inner() {
        Ty::StrSet(ns) if !ns.is_empty() => ns.clone(),
        Ty::StrLit(s) => vec![s.clone()],
        _ => match crate::infer::written_name(key_expr) {
            Some(s) => vec![s],
            None => return Ok(None),
        },
    };
    let desc_ty = b.node_ty(desc_expr.node_id());
    if !matches!(desc_ty.inner(), Ty::Shape(_) | Ty::Iface(_) | Ty::Dict(_) | Ty::Unknown) {
        return Ok(None);
    }
    let fields = b.a.shapes[shape_idx as usize].fields.clone();
    let all_opt = names.iter().all(|name| {
        fields.iter().any(|f| f.name == *name && f.may_be_absent())
    });
    if !all_opt {
        return Ok(None);
    }
    let (rv, ty, repr) = b.expr(target_expr)?;
    let target = b.materialise(rv, ty.clone(), repr);
    let target = b.snapshot(
        target,
        &ty,
        repr,
        b.rest_impure([Some(key_expr), Some(desc_expr)].into_iter()),
    );
    let (krv, kt, kr) = b.expr_as(key_expr, &Ty::Str, Repr::F64)?;
    let key = b.materialise(krv, kt, kr);
    let key = b.snapshot(key, &Ty::Str, Repr::F64, b.rest_impure(std::iter::once(Some(desc_expr))));
    let (rv, dt, dr) = b.expr(desc_expr)?;
    let described = b.materialise(rv, dt.clone(), dr);
    let (val, vt, vr) = match b.named_field_value(&described, &dt, "value", cx.span)? {
        Some((val_rv, vt, vr)) => (b.materialise(val_rv, vt.clone(), vr), vt, vr),
        None => (Operand::Const(Const::Undef), Ty::Undef, Repr::F64),
    };
    let join = b.fresh();
    for name in &names {
        let lit = Operand::Const(Const::Str(b.intern(name)));
        let eq = b.rt_call("ts_str_eq", vec![key.clone(), lit], Ty::Bool, Repr::Int);
        let cond = b.into_temp(eq, Ty::Bool, Repr::Int);
        let (hit, next) = (b.fresh(), b.fresh());
        b.terminate(Term::If { cond, then: hit, else_: next });
        b.start(hit);
        if let Some((index, f)) = fields.iter().enumerate().find(|(_, f)| f.name == *name) {
            match ty.inner() {
                Ty::Shape(si) => {
                    if let Some(base) = target.local() {
                        let (conv, _, _) = b.convert(RValue::Use(val.clone()), vt.clone(), vr, &f.ty, f.repr);
                        let place = Place::Field { base, index: index as u32, owner: FieldOwner::Shape(*si) };
                        b.store_into(&place, conv, &f.ty, f.repr);
                    }
                }
                Ty::Iface(_) => {
                    let (conv, ct, cr) = b.convert(RValue::Use(val.clone()), vt.clone(), vr, &f.ty, Repr::F64);
                    let stored = b.materialise(conv, ct, cr);
                    b.member_store(target.clone(), &ty, name, &f.ty, stored)?;
                }
                _ => {}
            }
        }
        b.terminate(Term::Goto(join));
        b.start(next);
    }
    b.terminate(Term::Goto(join));
    b.start(join);
    Ok(Some(b.convert(RValue::Use(target), ty, repr, &cx.ty, cx.repr)))
}

/// A getter defined on a function or interface view: the getter goes into the
/// receiver's property store under the accessor's name, where a read of the
/// property finds it and calls it.
fn define_function_getter<'a>(b: &mut Builder<'a>, cx: &Cx<'a>) -> R<Option<(RValue, Ty, Repr)>> {
    let [Some(function), Some(key), Some(descriptor)] =
        [0, 1, 2].map(|i| cx.call.arguments.get(i).and_then(|a| a.as_expression()))
    else {
        return Ok(None);
    };
    let target_view = match b.node_ty(function.node_id()).inner() {
        Ty::Fn(_) => None,
        Ty::Iface(view) => Some(*view),
        Ty::Shape(view) if b.a.viewed.contains(view) => Some(*view),
        _ => return Ok(None),
    };
    let Some(name) = crate::infer::written_name(key)
        .or_else(|| match b.a.index_plan(b.scope, key.node_id()) {
            Some(crate::infer::IndexKey::Named(s)) => Some(s.clone()),
            _ => None,
        })
        .or_else(|| match b.node_ty(key.node_id()).inner() {
            Ty::StrLit(s) | Ty::UniqueSym(s) => Some(s.clone()),
            _ => None,
        })
    else {
        return Ok(None);
    };
    let accessor = crate::infer::accessor_field(true, &name);
    if let Some(view) = target_view {
        if b.a.shapes[view as usize]
            .field(&name)
            .is_some_and(|(_, f)| crate::ty::single_valued(&f.ty))
        {
            return Ok(None);
        }
        let desc_ty = b.node_ty(descriptor.node_id());
        let has_get = matches!(
            desc_ty.inner(),
            Ty::Shape(d) if b.a.shapes[*d as usize].field("get").is_some_and(|(_, f)| {
                !f.optional && !f.ty.is_opt() && matches!(f.ty.inner(), Ty::Fn(_))
            })
        );
        if !has_get {
            return Ok(None);
        }
    } else {
        let Ty::Fn(defined) = cx.ty.inner() else { return Ok(None) };
        let holds = defined.properties.is_some_and(|p| b.a.shapes[p as usize].field(&accessor).is_some());
        if !holds {
            return Ok(None);
        }
    }
    let (rv, ty, repr) = b.expr(function)?;
    let target = b.materialise(rv, ty.clone(), repr);
    let target = b.snapshot(
        target,
        &ty,
        repr,
        b.rest_impure([Some(key), Some(descriptor)].into_iter()),
    );
    let (krv, kt, kr) = b.expr(key)?;
    b.materialise(krv, kt, kr);
    let (rv, dt, dr) = b.expr(descriptor)?;
    let described = b.materialise(rv, dt.clone(), dr);
    let Some((getter, gt, gr)) = b.named_field_value(&described, &dt, "get", cx.span)? else {
        return err(b.file, cx.span, "a getter's descriptor is an object written at the call");
    };
    // Held as a function answering an `unknown`, which is how every other
    // property of a function is held: a read of the name through a type that
    // declares it a plain member calls the getter without knowing what it was
    // written to answer.
    let (getter, gt, gr) = b.convert(getter, gt, gr, &crate::build::member::function_getter(), Repr::F64);
    if let Some(view) = target_view {
        let (getter_unk, ut, ur) = b.convert(getter, gt, gr, &Ty::Unknown, Repr::F64);
        let getter_unk = b.materialise(getter_unk, ut, ur);
        let view_target = if matches!(ty.inner(), Ty::Iface(_)) {
            target.clone()
        } else {
            let (vrv, vt, vr) = b.convert(RValue::Use(target.clone()), ty.clone(), repr, &Ty::Iface(view), Repr::F64);
            b.materialise(vrv, vt, vr)
        };
        b.view_property_set(view_target, view, &accessor, getter_unk);
        Ok(Some(b.convert(RValue::Use(target), ty, repr, &cx.ty, cx.repr)))
    } else {
        b.function_property_set(target.clone(), &accessor, getter, gt, gr);
        Ok(Some((RValue::Use(target), cx.ty.clone(), Repr::F64)))
    }
}

impl<'a> Builder<'a> {
    fn proto_slot_target(&self, class: &str, name: &str) -> Option<(String, Ty, Repr)> {
        if let Some(slot_ty) = self
            .a
            .classes
            .get(class)
            .and_then(|ci| ci.methods.get(name))
            .and_then(|sig| self.a.proto_method_overrides.get(&sig.ll_name))
            .and_then(|list| list.iter().find(|(c, m, _)| c == class && m == name))
            .map(|(_, _, t)| t.clone())
            .or_else(|| {
                self.a
                    .proto_method_overrides
                    .values()
                    .flatten()
                    .find(|(c, m, _)| c == class && m == name)
                    .map(|(_, _, t)| t.clone())
            })
        {
            Some((Analysis::proto_global(class, name), slot_ty, Repr::F64))
        } else {
            self.a
                .proto_slot(class, name)
                .map(|(slot_owner, slot)| (Analysis::proto_global(&slot_owner, name), slot.ty, slot.repr))
        }
    }

    /// Each property of a prototype object, a layout or an object made out
    /// of another prototype, stored into the slot `class` holds for it; only
    /// the `names` given where some are.
    pub(in crate::build) fn store_proto_slots(
        &mut self, class: &str, value: &Operand, ty: &Ty, names: Option<&[String]>, span: Span,
    ) -> R<()> {
        if let Ty::Dict(v) = ty.inner() {
            let vty = (**v).clone();
            if vty == Ty::Never {
                return Ok(());
            }
            let read_ty = vty.clone().opt();
            let mut slot_names: Vec<String> = Vec::new();
            if let Some(ns) = names {
                slot_names.extend(ns.iter().cloned());
            } else {
                let mut queue = std::collections::VecDeque::new();
                let mut seen: HashSet<String> = HashSet::default();
                queue.push_back(class.to_string());
                while let Some(k) = queue.pop_front() {
                    if !seen.insert(k.clone()) {
                        continue;
                    }
                    if let Some(ci) = self.a.classes.get(&k) {
                        for pf in &ci.proto {
                            if !slot_names.contains(&pf.name) {
                                slot_names.push(pf.name.clone());
                            }
                        }
                        if let Some(base) = &ci.base {
                            queue.push_back(base.clone());
                        }
                    }
                    if let Some(parent) = self.a.proto_parents.get(&k) {
                        queue.push_back(parent.clone());
                    }
                }
                for list in self.a.proto_method_overrides.values() {
                    for (c, m, _) in list {
                        if c == class && !slot_names.contains(m) {
                            slot_names.push(m.clone());
                        }
                    }
                }
            }
            for name in &slot_names {
                let Some((g, slot_ty, slot_repr)) = self.proto_slot_target(class, name) else {
                    continue;
                };
                let key = Operand::Const(Const::Str(self.intern(name)));
                let has = self.rt_call("ts_map_has_str", vec![value.clone(), key.clone()], Ty::Bool, Repr::Int);
                let has = self.into_temp(has, Ty::Bool, Repr::Int);
                let (then_bb, join_bb) = (self.fresh(), self.fresh());
                self.terminate(Term::If { cond: has, then: then_bb, else_: join_bb });
                self.start(then_bb);
                let raw = self.dict_get(value.clone(), key, &vty, read_ty.clone(), Repr::F64);
                let (rv, _, _) = self.convert(raw, read_ty.clone(), Repr::F64, &slot_ty, slot_repr);
                let v = self.materialise(rv, slot_ty, slot_repr);
                self.emit(StmtKind::Assign(Place::Global(g), RValue::Use(v)));
                self.terminate(Term::Goto(join_bb));
                self.start(join_bb);
            }
            return Ok(());
        }
        let fields = match ty.inner() {
            Ty::Class(c) => self.a.classes[c].fields.clone(),
            t => match t.named_shape() {
                Some(shape) => self.a.shapes[shape as usize].fields.clone(),
                None => return err(self.file, span, "a prototype's properties need a declared layout"),
            },
        };
        for field in &fields {
            if names.is_some_and(|n| !n.contains(&field.name)) {
                continue;
            }
            let Some((g, slot_ty, slot_repr)) = self.proto_slot_target(class, &field.name) else {
                continue;
            };
            let (rv, fty, fr) = self.member_value(value.clone(), ty, &field.name, &field.ty)?;
            let (rv, _, _) = self.convert(rv, fty, fr, &slot_ty, slot_repr);
            let v = self.materialise(rv, slot_ty, slot_repr);
            self.emit(StmtKind::Assign(Place::Global(g), RValue::Use(v)));
        }
        Ok(())
    }

    pub(in crate::build) fn set_map_prototype(
        &mut self,
        map: Operand,
        parent: Operand,
        parent_ty: &Ty,
        parent_repr: Repr,
    ) -> R<()> {
        if *parent_ty == Ty::Null {
            let call = self.rt_call("ts_map_set_null_proto", vec![map], Ty::Void, Repr::Int);
            self.emit(StmtKind::Eval(call));
            return Ok(());
        }
        let (prv, pty, pr) =
            self.convert(RValue::Use(parent), parent_ty.clone(), parent_repr, &Ty::Unknown, Repr::F64);
        let parent_unk = self.materialise(prv, pty, pr);
        let may_be_null = parent_ty.is_opt()
            || matches!(parent_ty.inner(), Ty::Unknown | Ty::Any | Ty::Sum(_));
        if may_be_null {
            let (rv, test_ty, tr) = self.instance_value_test(parent_unk.clone(), &Ty::Unknown, &Ty::Null)?;
            let is_null = self.materialise(rv, test_ty, tr);
            let (null_bb, proto_bb, join_bb) = (self.fresh(), self.fresh(), self.fresh());
            self.terminate(Term::If { cond: is_null, then: null_bb, else_: proto_bb });
            self.start(null_bb);
            let call = self.rt_call("ts_map_set_null_proto", vec![map.clone()], Ty::Void, Repr::Int);
            self.emit(StmtKind::Eval(call));
            self.terminate(Term::Goto(join_bb));
            self.start(proto_bb);
            let get_cb = self.map_proto_getter();
            let has_cb = self.property_has_getter(&Ty::Unknown, true)?;
            let call = self.rt_call(
                "ts_map_set_proto",
                vec![
                    map,
                    parent_unk,
                    Operand::Const(Const::FnRef(get_cb)),
                    Operand::Const(Const::FnRef(has_cb)),
                ],
                Ty::Void,
                Repr::Int,
            );
            self.emit(StmtKind::Eval(call));
            self.terminate(Term::Goto(join_bb));
            self.start(join_bb);
            return Ok(());
        }
        let get_cb = self.map_proto_getter();
        let has_cb = self.property_has_getter(&Ty::Unknown, true)?;
        let call = self.rt_call(
            "ts_map_set_proto",
            vec![
                map,
                parent_unk,
                Operand::Const(Const::FnRef(get_cb)),
                Operand::Const(Const::FnRef(has_cb)),
            ],
            Ty::Void,
            Repr::Int,
        );
        self.emit(StmtKind::Eval(call));
        Ok(())
    }

    pub(in crate::build) fn map_proto_getter(&mut self) -> String {
        if let Some(name) = &self.map_proto_getter_name {
            return name.clone();
        }
        let name = "ts.map.proto_get".to_string();
        self.map_proto_getter_name = Some(name.clone());
        if self.defer_witnesses {
            self.defer_helper(crate::build::DeferredHelper::MapProtoGetter {
                name: name.clone(),
            });
        } else if let Err(e) = self.emit_map_proto_getter(&name) {
            self.record(e);
        }
        name
    }

    pub(in crate::build) fn emit_map_proto_getter(&mut self, name: &str) -> R<()> {
        let body = self.build_map_proto_getter_body(name)?;
        self.extra.push(body);
        Ok(())
    }

    pub(in crate::build) fn build_map_proto_getter_body(&mut self, name: &str) -> R<Body> {
        let saved = self.swap_out();
        let saved_unwind_entry = std::mem::take(&mut self.unwind_entry);
        self.body = Body::new(name.to_string(), (Ty::Unknown, Repr::F64));
        self.body.small = true;
        let proto_l = self.body.new_local(Ty::Unknown, Repr::F64, None);
        let key_l = self.body.new_local(Ty::Str, Repr::F64, None);
        let receiver_l = self.body.new_local(Ty::Unknown, Repr::F64, None);
        self.body.params.extend([proto_l, key_l, receiver_l]);
        let entry = self.fresh();
        self.start_entry(entry);
        let proto = Operand::Copy(Place::Local(proto_l));
        let key = Operand::Copy(Place::Local(key_l));
        let receiver = Operand::Copy(Place::Local(receiver_l));
        let built = (|| -> R<()> {
            let is_nullish = self.is_nullish(proto.clone(), &Ty::Unknown);
            let (null_bb, check_bb) = (self.fresh(), self.fresh());
            self.terminate(Term::If { cond: is_nullish, then: null_bb, else_: check_bb });
            self.start(null_bb);
            self.terminate(Term::Return(Some(Operand::Const(Const::Undef))));
            self.start(check_bb);

            let dict_ty = Ty::Dict(Arc::new(Ty::Unknown));
            let (rv, test_ty, tr) = self.instance_value_test(proto.clone(), &Ty::Unknown, &dict_ty)?;
            let is_dict = self.materialise(rv, test_ty, tr);
            let (dict_bb, desc_bb) = (self.fresh(), self.fresh());
            self.terminate(Term::If { cond: is_dict, then: dict_bb, else_: desc_bb });
            self.start(dict_bb);
            let read = self.sum_get(&Ty::Unknown, &dict_ty, proto.clone());
            let dict_val = self.into_temp(read, dict_ty, Repr::F64);
            let rv = self.record_value(dict_val, key.clone());
            let result = self.materialise(rv, Ty::Unknown, Repr::F64);
            self.terminate(Term::Return(Some(result)));
            self.start(desc_bb);

            let out = self.temp(Ty::Unknown, Repr::F64);
            let join = self.fresh();
            self.desc_switch(
                &proto,
                Some(&Ty::Unknown),
                join,
                |_, ty| matches!(ty, Ty::Shape(_) | Ty::Class(_) | Ty::Fn(_) | Ty::Iface(_)),
                |b, object, holder| {
                    match holder {
                        Ty::Shape(shape) => {
                            let fields = b.a.shapes[*shape as usize].fields.clone();
                            if let Some(obj_local) = object.local() {
                                let mut entries = Vec::new();
                                let mut seen: HashSet<String> = HashSet::default();
                                for (index, field) in fields.into_iter().enumerate() {
                                    let Some((true, prop_name)) = crate::infer::accessor_half(&field.name) else {
                                        continue;
                                    };
                                    let Ty::Fn(gsig) = field.ty.inner().clone() else {
                                        continue;
                                    };
                                    let prop = prop_name.to_string();
                                    if seen.insert(prop.clone()) {
                                        entries.push((prop, (index, field, gsig)));
                                    }
                                }
                                b.switch_str_key(&key, entries, |b, (index, field, gsig)| {
                                    let getter_raw = b.into_temp(
                                        RValue::Load(Place::Field {
                                            base: obj_local,
                                            index: index as u32,
                                            owner: FieldOwner::Shape(*shape),
                                        }),
                                        field.ty.clone(),
                                        field.repr,
                                    );
                                    let getter = if field.ty.is_opt() {
                                        let absent = b.is_nullish(getter_raw.clone(), &field.ty);
                                        let (nil_bb, call_bb) = (b.fresh(), b.fresh());
                                        b.terminate(Term::If { cond: absent, then: nil_bb, else_: call_bb });
                                        b.start(nil_bb);
                                        b.terminate(Term::Return(Some(Operand::Const(Const::Undef))));
                                        b.start(call_bb);
                                        let (urv, uty, ur) = b.convert(
                                            RValue::Use(getter_raw),
                                            field.ty.clone(),
                                            field.repr,
                                            field.ty.inner(),
                                            Repr::F64,
                                        );
                                        b.materialise(urv, uty, ur)
                                    } else {
                                        getter_raw
                                    };
                                    let mut args = Vec::new();
                                    if let Some(this_ty) = &gsig.this_param {
                                        let (this_rv, this_t, this_r) = b.adapt_one(
                                            RValue::Use(receiver.clone()),
                                            Ty::Unknown,
                                            this_ty,
                                            Repr::F64,
                                        );
                                        args.push(b.materialise(this_rv, this_t, this_r));
                                    }
                                    if !gsig.rest {
                                        for p in &gsig.params {
                                            args.push(zero_of(p, Repr::F64));
                                        }
                                    }
                                    if gsig.ret == Ty::Void {
                                        let call = b.closure_call(Callee::Closure(getter), args, 0, Ty::Void, Repr::Int);
                                        b.emit(StmtKind::Eval(call));
                                        b.terminate(Term::Return(Some(Operand::Const(Const::Undef))));
                                    } else {
                                        let call = b.closure_call(
                                            Callee::Closure(getter),
                                            args,
                                            0,
                                            gsig.ret.clone(),
                                            Repr::F64,
                                        );
                                        let (boxed_rv, boxed_ty, boxed_r) = b.convert(
                                            call,
                                            gsig.ret.clone(),
                                            Repr::F64,
                                            &Ty::Unknown,
                                            Repr::F64,
                                        );
                                        let result = b.materialise(boxed_rv, boxed_ty, boxed_r);
                                        b.terminate(Term::Return(Some(result)));
                                    }
                                    Ok(())
                                })?;
                            }
                            let getter = b.property_getter(&Ty::Shape(*shape))?;
                            let call = b.user_call(
                                getter,
                                vec![object, key.clone(), Operand::Const(Const::Int(1))],
                                Ty::Unknown,
                                Repr::F64,
                            );
                            b.emit(StmtKind::Assign(Place::Local(out), call));
                        }
                        Ty::Class(c) => {
                            let getter = b.property_getter(&Ty::Class(c.clone()))?;
                            let call = b.user_call(
                                getter,
                                vec![object, key.clone(), Operand::Const(Const::Int(1))],
                                Ty::Unknown,
                                Repr::F64,
                            );
                            b.emit(StmtKind::Assign(Place::Local(out), call));
                        }
                        Ty::Fn(_) => {
                            let call = b.rt_call(
                                "ts_function_property_get",
                                vec![object, key.clone(), Operand::Const(Const::Int(1))],
                                Ty::Unknown,
                                Repr::F64,
                            );
                            b.emit(StmtKind::Assign(Place::Local(out), call));
                        }
                        Ty::Iface(v) => {
                            let rv = b.view_index_get(object, *v, key.clone());
                            b.emit(StmtKind::Assign(Place::Local(out), rv));
                        }
                        _ => {
                            b.emit(StmtKind::Assign(Place::Local(out), RValue::Use(Operand::Const(Const::Undef))));
                        }
                    }
                    Ok(())
                },
            )?;
            self.emit(StmtKind::Assign(Place::Local(out), RValue::Use(Operand::Const(Const::Undef))));
            self.terminate(Term::Goto(join));
            self.start(join);
            self.terminate(Term::Return(Some(Operand::Copy(Place::Local(out)))));
            Ok(())
        })();
        let body = std::mem::replace(&mut self.body, Body::new(String::new(), (Ty::Void, Repr::Int)));
        self.unwind_entry = saved_unwind_entry;
        self.swap_in(saved);
        built?;
        Ok(body)
    }

    pub(in crate::build) fn set_function_prototype(&mut self, function: Operand, parent: Operand, ty: &Ty) -> R<()> {
        if matches!(ty.inner(), Ty::Unknown | Ty::Any) {
            let parent = if *ty.inner() == Ty::Any {
                let (rv, t, r) = self.convert(RValue::Use(parent), ty.clone(), Repr::F64, &Ty::Unknown, Repr::F64);
                self.materialise(rv, t, r)
            } else {
                parent
            };
            let setter = self.dynamic_prototype_setter()?;
            let call = RValue::Call { func: Callee::Static(setter), args: vec![function, parent] };
            self.emit(StmtKind::Eval(call));
            return Ok(());
        }
        let getter = match ty.inner() {
            Ty::Null => Operand::Const(Const::Undef),
            Ty::Fn(_) => {
                self.used_rt.insert("ts_function_property_get");
                Operand::Const(Const::Global("ts_function_property_get"))
            }
            _ => Operand::Const(Const::FnRef(self.property_getter(ty)?)),
        };
        let has = if *ty == Ty::Null { Operand::Const(Const::Undef) }
            else { Operand::Const(Const::FnRef(self.property_has_getter(ty, true)?)) };
        let parent = if *ty == Ty::Null { Operand::Const(Const::Undef) } else { parent };
        let ops = if *ty == Ty::Null { Operand::Const(Const::Undef) }
            else { Operand::Const(Const::ElemOps(ty.clone())) };
        let call = self.rt_call("ts_function_property_set_prototype", vec![function, parent, ops, getter, has], Ty::Void, Repr::Int);
        self.emit(StmtKind::Eval(call));
        Ok(())
    }

    fn dynamic_prototype_setter(&mut self) -> R<String> {
        if let Some(name) = &self.prototype_setter {
            return Ok(name.clone());
        }
        let name = "ts.prototype.set".to_string();
        self.prototype_setter = Some(name.clone());
        if self.defer_witnesses {
            self.defer_helper(crate::build::DeferredHelper::DynamicProtoSetter {
                name: name.clone(),
            });
            return Ok(name);
        }
        match self.build_dynamic_prototype_setter_body(&name) {
            Ok(body) => {
                self.extra.push(body);
                Ok(name)
            }
            Err(e) => {
                self.prototype_setter = None;
                Err(e)
            }
        }
    }

    pub(in crate::build) fn build_dynamic_prototype_setter_body(&mut self, name: &str) -> R<Body> {
        let saved = self.swap_out();
        let saved_unwind_entry = std::mem::take(&mut self.unwind_entry);
        self.body = Body::new(name.to_string(), (Ty::Void, Repr::Int));
        self.body.small = true;
        let function = self.body.new_local(Ty::Fn(Arc::new(crate::ty::FnTy::any_fn())), Repr::F64, None);
        let parent = self.body.new_local(Ty::Unknown, Repr::F64, None);
        self.body.params.extend([function, parent]);
        let entry = self.fresh();
        self.start_entry(entry);
        let function = Operand::Copy(Place::Local(function));
        let parent = Operand::Copy(Place::Local(parent));
        let built = (|| -> R<()> {
            // 1. `null` parent clears the prototype.
            let (rv, test_ty, repr) = self.instance_value_test(parent.clone(), &Ty::Unknown, &Ty::Null)?;
            let cond = self.materialise(rv, test_ty, repr);
            let (found, next) = (self.fresh(), self.fresh());
            self.terminate(Term::If { cond, then: found, else_: next });
            self.start(found);
            let value = self.tagged_member_read(&Ty::Unknown, &Ty::Null, parent.clone(), Repr::F64);
            self.set_function_prototype(function.clone(), value, &Ty::Null)?;
            self.terminate(Term::Return(None));
            self.start(next);

            // 2. `Dict<Unknown>` parent installs the map property getter/has callbacks.
            let dict_ty = Ty::Dict(Arc::new(Ty::Unknown));
            let (rv, test_ty, repr) = self.instance_value_test(parent.clone(), &Ty::Unknown, &dict_ty)?;
            let cond = self.materialise(rv, test_ty, repr);
            let (found, next) = (self.fresh(), self.fresh());
            self.terminate(Term::If { cond, then: found, else_: next });
            self.start(found);
            let read = self.sum_get(&Ty::Unknown, &dict_ty, parent.clone());
            let value = self.into_temp(read, dict_ty.clone(), Repr::F64);
            self.used_rt.insert("ts_map_property_get");
            let has = Operand::Const(Const::FnRef(self.property_has_getter(&dict_ty, true)?));
            let call = self.rt_call(
                "ts_function_property_set_prototype",
                vec![
                    function.clone(),
                    value,
                    Operand::Const(Const::ElemOps(dict_ty)),
                    Operand::Const(Const::Global("ts_map_property_get")),
                    has,
                ],
                Ty::Void,
                Repr::Int,
            );
            self.emit(StmtKind::Eval(call));
            self.terminate(Term::Return(None));
            self.start(next);

            // 3. `Ty::Described`: O(1) `desc_switch` (filtered by `desc_allowed`) for
            //    shapes and class-constructor functions, plus ONE `DescIs(Word("function"))`
            //    arm in default for all plain functions.
            let join = self.fresh();
            self.desc_switch(
                &parent,
                Some(&Ty::Unknown),
                join,
                |_, ty| match ty {
                    Ty::Shape(_) => true,
                    Ty::Fn(sig) => crate::infer::class_constructed(sig).is_some(),
                    _ => false,
                },
                |b, value, holder| b.set_function_prototype(function.clone(), value, holder),
            )?;
            let is_fn = self.into_temp(
                RValue::DescIs {
                    value: parent.clone(),
                    ask: crate::mir::DescAsk::Word("function"),
                    tag: self.desc_tag(&Ty::Unknown),
                },
                Ty::Bool,
                Repr::Int,
            );
            let (fn_bb, fail_bb) = (self.fresh(), self.fresh());
            self.terminate(Term::If { cond: is_fn, then: fn_bb, else_: fail_bb });
            self.start(fn_bb);
            let any_fn = Ty::Fn(Arc::new(crate::ty::FnTy::any_fn()));
            let value = self.into_temp(
                RValue::SumGet {
                    value: parent.clone(),
                    ty: any_fn.clone(),
                    slot: crate::ty::SumSlot::Desc,
                },
                any_fn.clone(),
                Repr::F64,
            );
            self.set_function_prototype(function.clone(), value, &any_fn)?;
            self.terminate(Term::Goto(join));

            self.start(fail_bb);
            let invalid = self.rt_call("ts_unknown_cast", vec![], Ty::Void, Repr::Int);
            self.emit(StmtKind::Eval(invalid));
            self.terminate(Term::Unreachable);

            self.start(join);
            self.terminate(Term::Return(None));
            Ok(())
        })();
        let body = std::mem::replace(&mut self.body, Body::new(String::new(), (Ty::Void, Repr::Int)));
        self.unwind_entry = saved_unwind_entry;
        self.swap_in(saved);
        built?;
        Ok(body)
    }

    /// Each class a value typed `class` may be an instance of, in the block
    /// that has settled which: the class alone where nothing instantiated
    /// extends it, and an arm a class off the number in the value's header
    /// otherwise. `visit` is left in the block a name it did not answer
    /// falls to.
    pub(in crate::build) fn each_class_layout(
        &mut self, object: &Operand, class: &str, prototype: bool, mut visit: impl FnMut(&mut Self, &str) -> R<()>,
    ) -> R<()> {
        let candidates: Vec<String> = self.a.class_order.iter()
            .filter(|c| {
                self.a.instantiated.contains(*c)
                    && crate::infer::Infer::derives_from(self.a, c, class)
                    && self
                        .live_classes_filter
                        .as_ref()
                        .is_none_or(|live| c.as_str() == class || live.contains(c.as_str()))
            })
            .cloned()
            .collect();
        // The names the visit reads per class: the own ones, and where it
        // asks the prototype as well, what the chain puts there.
        let members = |b: &Self, c: &str| -> Vec<String> {
            let info = &b.a.classes[c];
            let own = info.fields.iter().map(|f| f.name.clone()).chain(info.getters.keys().cloned());
            if prototype { own.chain(b.class_proto_names(c)).collect() } else { own.collect() }
        };
        // A class only a type names has no instance to read a property of,
        // and its getters were never built.
        if candidates.is_empty() && self.a.unbuilt_classes.contains(class) {
            return Ok(());
        }
        let own = members(self, class);
        if candidates.iter().all(|c| members(self, c) == own) {
            return visit(self, class);
        }
        let mut plan = Vec::new();
        for candidate in candidates {
            let Some(id) = self.a.layout_id(&FieldOwner::Class(candidate.clone())) else {
                return err(self.file, self.span, format!(
                    "a property of a `{class}` under a name known as the program runs: `{candidate}` extends it \
                     with members of its own and its values carry no number to tell them by"));
            };
            plan.push((self.fresh(), id, candidate));
        }
        let (join, default) = (self.fresh(), self.fresh());
        let arms = plan.iter().map(|(block, id, _)| (Const::Int(i64::from(*id)), *block)).collect();
        let tag = self.into_temp(RValue::UnionIndex(object.clone()), Ty::Num, Repr::Int);
        self.terminate(Term::Switch { scrutinee: tag, arms, default });
        for (block, _, candidate) in plan {
            self.start(block);
            visit(self, &candidate)?;
            self.terminate(Term::Goto(join));
        }
        self.start(default);
        self.terminate(Term::Goto(join));
        self.start(join);
        Ok(())
    }

    pub(in crate::build) fn property_getter(&mut self, prototype: &Ty) -> R<String> {
        self.property_adapter(prototype, None)
    }

    pub(in crate::build) fn property_has_getter(&mut self, prototype: &Ty, inherited: bool) -> R<String> {
        self.property_adapter(prototype, Some(inherited))
    }

    fn property_adapter(&mut self, prototype: &Ty, presence: Option<bool>) -> R<String> {
        let canonical;
        let prototype = if !prototype.is_opt()
            && let Ty::Fn(sig) = prototype.inner()
            && !sig.construct
            && !sig.callable_constructor
            && !sig.abstract_construct
            && sig.properties.is_none()
            && crate::infer::class_constructed(sig).is_none()
        {
            canonical = Ty::Fn(Arc::new(crate::ty::FnTy::any_fn()));
            &canonical
        } else {
            prototype
        };
        let cache_key = (prototype.clone(), presence);
        if let Some(name) = self.property_getters.get(&cache_key) { return Ok(name.clone()); }
        let name = format!("ts.property.get.{}", self.property_getters.len());
        self.property_getters.insert(cache_key.clone(), name.clone());
        if self.defer_witnesses {
            self.defer_helper(crate::build::DeferredHelper::PropertyAdapter {
                name: name.clone(),
                prototype: prototype.clone(),
                presence,
            });
            return Ok(name);
        }
        match self.build_property_adapter_body(&name, prototype, presence) {
            Ok(body) => {
                self.extra.push(body);
                Ok(name)
            }
            Err(e) => {
                self.property_getters.remove(&cache_key);
                Err(e)
            }
        }
    }

    pub(in crate::build) fn build_property_adapter_body(
        &mut self,
        name: &str,
        prototype: &Ty,
        presence: Option<bool>,
    ) -> R<Body> {
        let saved = self.swap_out();
        // C prototype callbacks and witness slots share an i64 result ABI.
        let (result_ty, result_repr) = if presence.is_some() { (Ty::Num, Repr::Int) } else { (Ty::Unknown, Repr::F64) };
        self.body = Body::new(name.to_string(), (result_ty, result_repr));
        let receiver = self.body.new_local(prototype.clone(), Repr::F64, None);
        let key = self.body.new_local(Ty::Str, Repr::F64, None);
        // The count a witness slot's caller passes, and the C prototype
        // chain passes as one: `TsPropertyGet` in `rt.h` is the signature
        // both call this at, and on WebAssembly the call is held to it.
        let count = self.body.new_local(Ty::Num, Repr::Int, None);
        self.body.params.extend([receiver, key, count]);
        let entry = self.fresh();
        self.start_entry(entry);
        let receiver = Operand::Copy(Place::Local(receiver));
        let key = Operand::Copy(Place::Local(key));
        let built = (|| -> R<()> {
            if let Some(inherited) = presence {
                let rv = self.object_has_property(receiver, prototype, key, inherited)?;
                let cond = self.materialise(rv, Ty::Bool, Repr::Int);
                let found = self.fresh();
                let missing = self.fresh();
                self.terminate(Term::If { cond, then: found, else_: missing });
                self.start(found);
                self.terminate(Term::Return(Some(Operand::Const(Const::Int(1)))));
                self.start(missing);
                self.terminate(Term::Return(Some(Operand::Const(Const::Int(0)))));
                return Ok(());
            }
            match prototype.inner() {
                Ty::Iface(view) => {
                    let rv = self.view_index_get(receiver, *view, key);
                    let result = self.materialise(rv, Ty::Unknown, Repr::F64);
                    self.terminate(Term::Return(Some(result)));
                }
                Ty::Dict(value) => {
                    if matches!(value.inner(), Ty::Unknown | Ty::Any)
                        || (crate::ty::describable(value) && crate::rt::any_kind(value.inner(), false) != 9)
                    {
                        let rv = self.record_value(receiver, key);
                        let result = self.materialise(rv, Ty::Unknown, Repr::F64);
                        self.terminate(Term::Return(Some(result)));
                    } else {
                        let held = (**value).clone().opt();
                        let rv = self.dict_get(receiver, key, value, held.clone(), Repr::F64);
                        let (rv, ty, repr) = self.convert(rv, held, Repr::F64, &Ty::Unknown, Repr::F64);
                        let result = self.materialise(rv, ty, repr);
                        self.terminate(Term::Return(Some(result)));
                    }
                }
                Ty::Shape(shape) => {
                    enum ShapeReadEntry {
                        Getter {
                            index: usize,
                            field: crate::infer::Field,
                            gsig: Arc<crate::ty::FnTy>,
                            recv_local: LocalId,
                        },
                        Data(crate::infer::Field),
                    }
                    let fields = self.a.shapes[*shape as usize].fields.clone();
                    let mut entries: Vec<(String, ShapeReadEntry)> = Vec::new();
                    let mut seen: HashSet<String> = HashSet::default();
                    for (index, field) in fields.into_iter().enumerate() {
                        if let Some((is_getter, prop_name)) = crate::infer::accessor_half(&field.name) {
                            if !is_getter {
                                continue;
                            }
                            let Ty::Fn(gsig) = field.ty.inner().clone() else {
                                continue;
                            };
                            let Some(recv_local) = receiver.local() else {
                                continue;
                            };
                            let prop = prop_name.to_string();
                            if seen.insert(prop.clone()) {
                                entries.push((
                                    prop,
                                    ShapeReadEntry::Getter { index, field, gsig, recv_local },
                                ));
                            }
                        } else if seen.insert(field.name.clone()) {
                            entries.push((field.name.clone(), ShapeReadEntry::Data(field)));
                        }
                    }
                    self.switch_str_key(&key, entries, |b, entry| {
                        match entry {
                            ShapeReadEntry::Getter { index, field, gsig, recv_local } => {
                                let getter_raw = b.into_temp(
                                    RValue::Load(Place::Field {
                                        base: recv_local,
                                        index: index as u32,
                                        owner: FieldOwner::Shape(*shape),
                                    }),
                                    field.ty.clone(),
                                    field.repr,
                                );
                                let getter = if field.ty.is_opt() {
                                    let absent = b.is_nullish(getter_raw.clone(), &field.ty);
                                    let (nil_bb, call_bb) = (b.fresh(), b.fresh());
                                    b.terminate(Term::If { cond: absent, then: nil_bb, else_: call_bb });
                                    b.start(nil_bb);
                                    b.terminate(Term::Return(Some(Operand::Const(Const::Undef))));
                                    b.start(call_bb);
                                    let (urv, uty, ur) = b.convert(
                                        RValue::Use(getter_raw),
                                        field.ty.clone(),
                                        field.repr,
                                        field.ty.inner(),
                                        Repr::F64,
                                    );
                                    b.materialise(urv, uty, ur)
                                } else {
                                    getter_raw
                                };
                                let mut args = Vec::new();
                                if let Some(this_ty) = &gsig.this_param {
                                    let can_direct = matches!(this_ty.inner(), Ty::Any | Ty::Unknown) || {
                                        let boxed = std::cell::RefCell::default();
                                        let assuming = std::cell::RefCell::default();
                                        let widened = std::cell::RefCell::default();
                                        let viewed = std::cell::RefCell::default();
                                        let relation = crate::relation::TypeRelation {
                                            a: b.a,
                                            boxed: &boxed,
                                            assuming: &assuming,
                                            widened: &widened,
                                            viewed: &viewed,
                                            no_views: false,
                                            type_level: false,
                                            js_erased: false,
                                        };
                                        relation.compatible(prototype, this_ty)
                                    };
                                    let (this_rv, this_t, this_r) = if can_direct {
                                        b.convert(RValue::Use(receiver.clone()), prototype.clone(), Repr::F64, this_ty, Repr::F64)
                                    } else {
                                        let (brv, bt, br) = b.convert(
                                            RValue::Use(receiver.clone()),
                                            prototype.clone(),
                                            Repr::F64,
                                            &Ty::Unknown,
                                            Repr::F64,
                                        );
                                        let boxed_recv = b.materialise(brv, bt, br);
                                        b.adapt_one(RValue::Use(boxed_recv), Ty::Unknown, this_ty, Repr::F64)
                                    };
                                    args.push(b.materialise(this_rv, this_t, this_r));
                                }
                                if !gsig.rest {
                                    for p in &gsig.params {
                                        args.push(zero_of(p, Repr::F64));
                                    }
                                }
                                if gsig.ret == Ty::Void {
                                    let call = b.closure_call(Callee::Closure(getter), args, 0, Ty::Void, Repr::Int);
                                    b.emit(StmtKind::Eval(call));
                                    b.terminate(Term::Return(Some(Operand::Const(Const::Undef))));
                                } else {
                                    let call = b.closure_call(Callee::Closure(getter), args, 0, gsig.ret.clone(), Repr::F64);
                                    let (rv, ty, repr) = b.convert(call, gsig.ret.clone(), Repr::F64, &Ty::Unknown, Repr::F64);
                                    let result = b.materialise(rv, ty, repr);
                                    b.terminate(Term::Return(Some(result)));
                                }
                            }
                            ShapeReadEntry::Data(field) => {
                                let (rv, ty, repr) = b.member_value(receiver.clone(), prototype, &field.name, &field.ty)?;
                                if !ty.is_opt() && ty.is_ptr() && !matches!(ty, Ty::Unknown | Ty::Any | Ty::Sum(_)) {
                                    let val = b.materialise(rv, ty.clone(), repr);
                                    let absent = b.into_temp(
                                        RValue::Binary(BinOp::Eq, val.clone(), Operand::Const(Const::Undef)),
                                        Ty::Bool,
                                        Repr::Int,
                                    );
                                    let (nil, present) = (b.fresh(), b.fresh());
                                    b.terminate(Term::If { cond: absent, then: nil, else_: present });
                                    b.start(nil);
                                    b.terminate(Term::Return(Some(Operand::Const(Const::Undef))));
                                    b.start(present);
                                    let (rv, ty, repr) = b.convert(RValue::Use(val), ty, repr, &Ty::Unknown, Repr::F64);
                                    let result = b.materialise(rv, ty, repr);
                                    b.terminate(Term::Return(Some(result)));
                                } else {
                                    let (rv, ty, repr) = b.convert(rv, ty, repr, &Ty::Unknown, Repr::F64);
                                    let result = b.materialise(rv, ty, repr);
                                    b.terminate(Term::Return(Some(result)));
                                }
                            }
                        }
                        Ok(())
                    })?;
                    let other = if self.may_hold_rest(*shape) {
                        self.rest_value(&receiver, *shape, key.clone())?
                    } else {
                        Operand::Const(Const::Undef)
                    };
                    self.terminate(Term::Return(Some(other)));
                }
                // A function's own `name` and `length` are its table's, a class
                // constructor's statics are its class's, and anything else is
                // a property the program put on it.
                Ty::Fn(sig) => {
                    enum FnReadEntry {
                        Meta(RValue, Ty),
                        Static(String),
                    }
                    let mut entries: Vec<(String, FnReadEntry)> = Vec::new();
                    let mut seen: HashSet<String> = HashSet::default();
                    for meta in ["name", "length"] {
                        if let Some((rv, t)) = self.function_meta(receiver.clone(), prototype, meta) {
                            seen.insert(meta.to_string());
                            entries.push((meta.to_string(), FnReadEntry::Meta(rv, t)));
                        }
                    }
                    let through = crate::infer::class_constructed(sig).map(|class| {
                        for sname in self.class_static_names(&class, false, true) {
                            if seen.insert(sname.clone()) {
                                entries.push((sname.clone(), FnReadEntry::Static(sname)));
                            }
                        }
                        crate::build::statics::Statics::Value(receiver.clone(), class)
                    });
                    self.switch_str_key(&key, entries, |b, entry| {
                        match entry {
                            FnReadEntry::Meta(rv, t) => {
                                let held = b.materialise(rv, t.clone(), Repr::F64);
                                let (rv, ty, repr) = b.convert(RValue::Use(held), t, Repr::F64, &Ty::Unknown, Repr::F64);
                                let result = b.materialise(rv, ty, repr);
                                b.terminate(Term::Return(Some(result)));
                            }
                            FnReadEntry::Static(sname) => {
                                let through = through.as_ref().expect("class static receiver");
                                let (rv, ty, repr) = match b.static_get(through, &sname, None, b.span)? {
                                    Some(got) => got,
                                    None => (RValue::Use(Operand::Const(Const::Undef)), Ty::Undef, Repr::F64),
                                };
                                let (rv, ty, repr) = b.convert(rv, ty, repr, &Ty::Unknown, Repr::F64);
                                let result = b.materialise(rv, ty, repr);
                                b.terminate(Term::Return(Some(result)));
                            }
                        }
                        Ok(())
                    })?;
                    let rv = self.rt_call(
                        "ts_function_property_get",
                        vec![receiver, key, Operand::Const(Const::Int(1))],
                        Ty::Unknown,
                        Repr::F64,
                    );
                    let result = self.materialise(rv, Ty::Unknown, Repr::F64);
                    self.terminate(Term::Return(Some(result)));
                }
                // A class answers with a field or a getter of that name,
                // of whichever class the value is.
                Ty::Class(class) => {
                    enum ClassReadEntry {
                        Data { name: String, member: Ty },
                        Method(String),
                        Constructor,
                    }
                    let class = class.clone();
                    self.each_class_layout(&receiver, &class, false, |b, held| {
                        let of = Ty::Class(held.to_string());
                        let info = &b.a.classes[held];
                        let mut seen: HashSet<String> = HashSet::default();
                        let mut getter_names: Vec<String> = info.getters.keys().cloned().collect();
                        getter_names.sort();
                        let names: Vec<String> = info.fields.iter().map(|f| f.name.clone())
                            .chain(getter_names)
                            .chain(b.a.proto_slot_names(held))
                            .filter(|name| !name.starts_with('#') && !name.starts_with("@@") && seen.insert(name.clone()))
                            .collect();
                        let mut entries: Vec<(String, ClassReadEntry)> = Vec::new();
                        for name in names {
                            let Some(member) = b.a.data_member(&of, &name) else { continue };
                            entries.push((name.clone(), ClassReadEntry::Data { name, member }));
                        }
                        let mut method_names: Vec<String> = info.methods.keys()
                            .filter(|mname| {
                                !mname.starts_with('#')
                                    && !mname.starts_with("@@")
                                    && !seen.contains(*mname)
                                    && !info.abstract_members.iter().any(|s| matches!(s, crate::infer::VSlot::Method(n) if n == *mname))
                            })
                            .cloned()
                            .collect();
                        method_names.sort();
                        for mname in method_names {
                            if seen.insert(mname.clone()) {
                                entries.push((mname.clone(), ClassReadEntry::Method(mname)));
                            }
                        }
                        if !seen.contains("constructor")
                            && !b.a.unbuilt_classes.contains(held)
                            && !info.is_abstract
                            && crate::infer::Infer::native_of(b.a, held).is_none()
                            && !b.a.proto_objects.values().any(|p| p == held)
                            && !b.a.class_closures.get(held).is_some_and(|local| !local.global)
                            && b.a.described.contains(&Ty::Fn(Arc::new(info.constructor_type())))
                        {
                            entries.push(("constructor".to_string(), ClassReadEntry::Constructor));
                        }
                        b.switch_str_key(&key, entries, |b, entry| {
                            match entry {
                                ClassReadEntry::Data { name, member } => {
                                    let (rv, ty, repr) = b.member_value(receiver.clone(), &of, &name, &member)?;
                                    if !ty.is_opt() && ty.is_ptr() && !matches!(ty, Ty::Unknown | Ty::Any | Ty::Sum(_)) {
                                        let val = b.materialise(rv, ty.clone(), repr);
                                        let absent = b.into_temp(
                                            RValue::Binary(BinOp::Eq, val.clone(), Operand::Const(Const::Undef)),
                                            Ty::Bool,
                                            Repr::Int,
                                        );
                                        let (nil, present) = (b.fresh(), b.fresh());
                                        b.terminate(Term::If { cond: absent, then: nil, else_: present });
                                        b.start(nil);
                                        b.terminate(Term::Return(Some(Operand::Const(Const::Undef))));
                                        b.start(present);
                                        let (rv, ty, repr) = b.convert(RValue::Use(val), ty, repr, &Ty::Unknown, Repr::F64);
                                        let result = b.materialise(rv, ty, repr);
                                        b.terminate(Term::Return(Some(result)));
                                    } else {
                                        let (rv, ty, repr) = b.convert(rv, ty, repr, &Ty::Unknown, Repr::F64);
                                        let result = b.materialise(rv, ty, repr);
                                        b.terminate(Term::Return(Some(result)));
                                    }
                                }
                                ClassReadEntry::Method(mname) => {
                                    let (rv, ty, repr) = b.class_method_value(
                                        held,
                                        &mname,
                                        receiver.clone(),
                                        &Ty::Unknown,
                                        Repr::F64,
                                        b.span,
                                        crate::build::witness::MethodThis::Object,
                                    )?;
                                    let result = b.materialise(rv, ty, repr);
                                    b.terminate(Term::Return(Some(result)));
                                }
                                ClassReadEntry::Constructor => {
                                    let (rv, ty, repr) = b.constructor_value(held, b.span)?;
                                    let (rv, ty, repr) = b.convert(rv, ty, repr, &Ty::Unknown, Repr::F64);
                                    let result = b.materialise(rv, ty, repr);
                                    b.terminate(Term::Return(Some(result)));
                                }
                            }
                            Ok(())
                        })?;
                        Ok(())
                    })?;
                    let has_rest = crate::infer::class_rest_slot(self.a, &class).is_some();
                    let has_ip = self.a.classes.get(&class).is_some_and(|ci| ci.instance_proto.is_some());
                    if has_rest && has_ip {
                        let in_rest = self.class_rest_has(&receiver, &class, key.clone())?;
                        let (rest_bb, proto_bb) = (self.fresh(), self.fresh());
                        self.terminate(Term::If { cond: in_rest, then: rest_bb, else_: proto_bb });
                        self.start(rest_bb);
                        let val = self.class_rest_get(&receiver, &class, key.clone())?;
                        self.terminate(Term::Return(Some(val)));
                        self.start(proto_bb);
                        let val = self.class_instance_proto_get(&receiver, &class, key)?;
                        self.terminate(Term::Return(Some(val)));
                    } else if has_rest {
                        let val = self.class_rest_get(&receiver, &class, key)?;
                        self.terminate(Term::Return(Some(val)));
                    } else if has_ip {
                        let val = self.class_instance_proto_get(&receiver, &class, key)?;
                        self.terminate(Term::Return(Some(val)));
                    } else {
                        self.terminate(Term::Return(Some(Operand::Const(Const::Undef))));
                    }
                }
                // A typed array answers with a numeric/bigint element under an
                // index and its length under `length`.
                Ty::TypedArray(prim) => {
                    let prim = *prim;
                    let base = receiver.local().expect("an adapter's receiver is a local");
                    let length = self.into_temp(RValue::Len(receiver.clone()), Ty::Num, Repr::Int);
                    let index = self.rt_call("ts_index_key", vec![key.clone()], Ty::Num, Repr::Int);
                    let index = self.into_temp(index, Ty::Num, Repr::Int);
                    let low = self.into_temp(RValue::Binary(BinOp::Ge, index.clone(), Operand::Const(Const::Int(0))), Ty::Bool, Repr::Int);
                    let high = self.into_temp(RValue::Binary(BinOp::Lt, index.clone(), length.clone()), Ty::Bool, Repr::Int);
                    let inside = self.into_temp(RValue::Binary(BinOp::BitAnd, low, high), Ty::Bool, Repr::Int);
                    let (at, named) = (self.fresh(), self.fresh());
                    self.terminate(Term::If { cond: inside, then: at, else_: named });
                    self.start(at);
                    let load = RValue::Load(Place::Index { base, index: Box::new(index) });
                    let (load, elem_ty, elem_repr) = self.elem_after_load(prim, load);
                    let held = self.into_temp(load, elem_ty.clone(), elem_repr);
                    let (rv, ty, repr) = self.convert(RValue::Use(held), elem_ty, elem_repr, &Ty::Unknown, Repr::F64);
                    let result = self.materialise(rv, ty, repr);
                    self.terminate(Term::Return(Some(result)));
                    self.start(named);
                    let name = Operand::Const(Const::Str(self.intern("length")));
                    let test = self.rt_call("ts_str_eq", vec![key, name], Ty::Bool, Repr::Int);
                    let cond = self.into_temp(test, Ty::Bool, Repr::Int);
                    let (is, other) = (self.fresh(), self.fresh());
                    self.terminate(Term::If { cond, then: is, else_: other });
                    self.start(is);
                    let (rv, ty, repr) = self.convert(RValue::Use(length), Ty::Num, Repr::Int, &Ty::Unknown, Repr::F64);
                    let result = self.materialise(rv, ty, repr);
                    self.terminate(Term::Return(Some(result)));
                    self.start(other);
                    self.terminate(Term::Return(Some(Operand::Const(Const::Undef))));
                }
                // An array answers with an element under an index and its
                // length under that name.
                Ty::Array(elem) => {
                    let elem = (**elem).clone();
                    let base = receiver.local().expect("an adapter's receiver is a local");
                    let length = self.into_temp(RValue::Len(receiver.clone()), Ty::Num, Repr::Int);
                    let index = self.rt_call("ts_index_key", vec![key.clone()], Ty::Num, Repr::Int);
                    let index = self.into_temp(index, Ty::Num, Repr::Int);
                    let low = self.into_temp(RValue::Binary(BinOp::Ge, index.clone(), Operand::Const(Const::Int(0))), Ty::Bool, Repr::Int);
                    let high = self.into_temp(RValue::Binary(BinOp::Lt, index.clone(), length.clone()), Ty::Bool, Repr::Int);
                    let inside = self.into_temp(RValue::Binary(BinOp::BitAnd, low, high), Ty::Bool, Repr::Int);
                    let (at, named) = (self.fresh(), self.fresh());
                    self.terminate(Term::If { cond: inside, then: at, else_: named });
                    self.start(at);
                    let result = if elem == Ty::Unknown {
                        let read = self.rt_call("ts_array_unknown_at", vec![receiver.clone(), index], Ty::Unknown, Repr::F64);
                        self.materialise(read, Ty::Unknown, Repr::F64)
                    } else {
                        let load = RValue::Load(Place::Index { base, index: Box::new(index) });
                        let held = self.into_temp(load, elem.clone(), Repr::F64);
                        let (rv, ty, repr) = self.convert(RValue::Use(held), elem, Repr::F64, &Ty::Unknown, Repr::F64);
                        self.materialise(rv, ty, repr)
                    };
                    self.terminate(Term::Return(Some(result)));
                    self.start(named);
                    let name = Operand::Const(Const::Str(self.intern("length")));
                    let test = self.rt_call("ts_str_eq", vec![key, name], Ty::Bool, Repr::Int);
                    let cond = self.into_temp(test, Ty::Bool, Repr::Int);
                    let (is, other) = (self.fresh(), self.fresh());
                    self.terminate(Term::If { cond, then: is, else_: other });
                    self.start(is);
                    let (rv, ty, repr) = self.convert(RValue::Use(length), Ty::Num, Repr::Int, &Ty::Unknown, Repr::F64);
                    let result = self.materialise(rv, ty, repr);
                    self.terminate(Term::Return(Some(result)));
                    self.start(other);
                    self.terminate(Term::Return(Some(Operand::Const(Const::Undef))));
                }
                // A string answers with a character under an index and its
                // UTF-16 code unit count under `length`.
                Ty::Str | Ty::StrLit(_) | Ty::StrSet(_) => {
                    let length = self.rt_call("ts_str_u16_len", vec![receiver.clone()], Ty::Num, Repr::Int);
                    let length = self.into_temp(length, Ty::Num, Repr::Int);
                    let index = self.rt_call("ts_index_key", vec![key.clone()], Ty::Num, Repr::Int);
                    let index = self.into_temp(index, Ty::Num, Repr::Int);
                    let low = self.into_temp(RValue::Binary(BinOp::Ge, index.clone(), Operand::Const(Const::Int(0))), Ty::Bool, Repr::Int);
                    let high = self.into_temp(RValue::Binary(BinOp::Lt, index.clone(), length.clone()), Ty::Bool, Repr::Int);
                    let inside = self.into_temp(RValue::Binary(BinOp::BitAnd, low, high), Ty::Bool, Repr::Int);
                    let (at, named) = (self.fresh(), self.fresh());
                    self.terminate(Term::If { cond: inside, then: at, else_: named });
                    self.start(at);
                    self.str_index_used = true;
                    let ch = RValue::Call { func: Callee::Static("ts.str.index.i".to_string()), args: vec![receiver, index] };
                    let (rv, ty, repr) = self.convert(ch, Ty::Str.opt(), Repr::F64, &Ty::Unknown, Repr::F64);
                    let result = self.materialise(rv, ty, repr);
                    self.terminate(Term::Return(Some(result)));
                    self.start(named);
                    let name = Operand::Const(Const::Str(self.intern("length")));
                    let test = self.rt_call("ts_str_eq", vec![key, name], Ty::Bool, Repr::Int);
                    let cond = self.into_temp(test, Ty::Bool, Repr::Int);
                    let (is, other) = (self.fresh(), self.fresh());
                    self.terminate(Term::If { cond, then: is, else_: other });
                    self.start(is);
                    let (rv, ty, repr) = self.convert(RValue::Use(length), Ty::Num, Repr::Int, &Ty::Unknown, Repr::F64);
                    let result = self.materialise(rv, ty, repr);
                    self.terminate(Term::Return(Some(result)));
                    self.start(other);
                    self.terminate(Term::Return(Some(Operand::Const(Const::Undef))));
                }
                // A tuple answers with an element under a literal index and its
                // length under `length`.
                Ty::Tuple(items) => {
                    let items = items.clone();
                    let Some(&shape) = self.a.tuple_shape.get(items.as_slice()) else {
                        return err(self.file, self.span, "unknown tuple layout");
                    };
                    let base = receiver.local().expect("an adapter's receiver is a local");
                    let owner = FieldOwner::Tuple(shape);
                    let length = self.into_temp(
                        RValue::Load(Place::Field { base, index: items.len() as u32, owner: owner.clone() }),
                        Ty::Num,
                        Repr::Int,
                    );
                    let index = self.rt_call("ts_index_key", vec![key.clone()], Ty::Num, Repr::Int);
                    let index = self.into_temp(index, Ty::Num, Repr::Int);
                    let in_bounds = self.into_temp(
                        RValue::Binary(BinOp::Lt, index.clone(), length.clone()),
                        Ty::Bool,
                        Repr::Int,
                    );
                    let (check_idx, named) = (self.fresh(), self.fresh());
                    self.terminate(Term::If { cond: in_bounds, then: check_idx, else_: named });
                    self.start(check_idx);
                    let mut arms = Vec::with_capacity(items.len());
                    let mut blocks = Vec::with_capacity(items.len());
                    for (i, item_ty) in items.iter().enumerate() {
                        let b = self.fresh();
                        arms.push((Const::Int(i as i64), b));
                        blocks.push((b, i, item_ty.clone()));
                    }
                    self.terminate(Term::Switch { scrutinee: index, arms, default: named });
                    for (b, i, item_ty) in blocks {
                        self.start(b);
                        let load = RValue::Load(Place::Field { base, index: i as u32, owner: owner.clone() });
                        let (rv, ty, repr) = self.convert(load, item_ty, Repr::F64, &Ty::Unknown, Repr::F64);
                        let result = self.materialise(rv, ty, repr);
                        self.terminate(Term::Return(Some(result)));
                    }
                    self.start(named);
                    let name = Operand::Const(Const::Str(self.intern("length")));
                    let test = self.rt_call("ts_str_eq", vec![key, name], Ty::Bool, Repr::Int);
                    let cond = self.into_temp(test, Ty::Bool, Repr::Int);
                    let (is, other) = (self.fresh(), self.fresh());
                    self.terminate(Term::If { cond, then: is, else_: other });
                    self.start(is);
                    let (rv, ty, repr) = self.convert(RValue::Use(length), Ty::Num, Repr::Int, &Ty::Unknown, Repr::F64);
                    let result = self.materialise(rv, ty, repr);
                    self.terminate(Term::Return(Some(result)));
                    self.start(other);
                    self.terminate(Term::Return(Some(Operand::Const(Const::Undef))));
                }
                // A value that is one of several is asked which, and answers
                // as that one does.
                Ty::Sum(_) | Ty::Union(_) | Ty::Unknown => {
                    let empty_sum = matches!(prototype.inner(), Ty::Sum(_))
                        && self.a.tagged_slots(prototype.inner()).is_none_or(|s| s.is_empty());
                    if empty_sum {
                        let refuse = self.rt_call("ts_unknown_opaque", vec![], Ty::Void, Repr::Int);
                        self.emit(StmtKind::Eval(refuse));
                        self.terminate(Term::Unreachable);
                    } else {
                        let span = self.span;
                        let whole = receiver.clone();
                        let of = prototype.inner().clone();
                        let (rv, ty, repr) = self.dispatch_members(receiver, prototype.inner(), Ty::Unknown, Repr::F64, span, |b, held, member| {
                            if member == Ty::Described {
                                let out = b.described_property_get(&whole, &of, key.clone())?;
                                return Ok((RValue::Use(out), Ty::Unknown, Repr::F64));
                            }
                            let getter = b.property_getter(&member)?;
                            let call = b.user_call(
                                getter,
                                vec![held, key.clone(), Operand::Const(Const::Int(1))],
                                Ty::Unknown,
                                Repr::F64,
                            );
                            Ok((call, Ty::Unknown, Repr::F64))
                        })?;
                        let result = self.materialise(rv, ty, repr);
                        self.terminate(Term::Return(Some(result)));
                    }
                }
                // Node's `TypeError`, in node's words.
                Ty::Null | Ty::Undef | Ty::Void => {
                    let is_null = i64::from(*prototype.inner() == Ty::Null);
                    let throws = self.rt_call("ts_null_read", vec![Operand::Const(Const::Int(is_null)), key], Ty::Void, Repr::Int);
                    self.emit(StmtKind::Eval(throws));
                    self.terminate(Term::Unreachable);
                }
                // Primitives with no own properties answer `undefined` for non-inherited keys
                // and throw if an inherited `Object.prototype` property is requested dynamically.
                Ty::Num | Ty::NumSet(_) | Ty::Bool | Ty::BoolLit(_) | Ty::BigInt => {
                    let absent = self.rt_call("ts_layout_key_absent", vec![key], Ty::Void, Repr::Int);
                    self.emit(StmtKind::Eval(absent));
                    self.terminate(Term::Return(Some(Operand::Const(Const::Undef))));
                }
                Ty::Module(crate::loader::Dep::Builtin("globalThis")) => {
                    let rec = self.global_record(&Ty::Unknown)?;
                    let rv = self.record_value(rec, key);
                    let result = self.materialise(rv, Ty::Unknown, Repr::F64);
                    self.terminate(Term::Return(Some(result)));
                }
                Ty::Module(crate::loader::Dep::Builtin(module)) => {
                    let mut seen: HashSet<String> = HashSet::default();
                    let mut entries: Vec<(String, Option<&'static crate::api::Member>)> = Vec::new();
                    for m in crate::api::all().filter(|m| m.surface == *module && !m.is_setter) {
                        if seen.insert(m.name.to_string()) {
                            entries.push((m.name.to_string(), Some(m)));
                        }
                    }
                    for (_, classes) in crate::api::MODULE_CLASSES.iter().filter(|(s, _)| *s == *module) {
                        for &c in *classes {
                            if seen.insert(c.to_string()) {
                                entries.push((c.to_string(), None));
                            }
                        }
                    }
                    if let Some(overlay) = self.a.overlay_names.get(*module) {
                        let mut sorted: Vec<&String> = overlay.iter().collect();
                        sorted.sort();
                        for name in sorted {
                            if seen.insert(name.clone()) {
                                entries.push((name.clone(), None));
                            }
                        }
                    }
                    self.switch_str_key(&key, entries, |b, member| {
                        if let Some(m) = member
                            && m.has_value()
                            && crate::api::typed::value(b.a, m).is_some()
                            && let Ok((rv, ty, repr)) = b.api_as_value(m, b.span)
                        {
                            let (rv, ty, repr) = b.convert(rv, ty, repr, &Ty::Unknown, Repr::F64);
                            let result = b.materialise(rv, ty, repr);
                            b.terminate(Term::Return(Some(result)));
                        } else {
                            let refuse = b.rt_call("ts_unknown_opaque", vec![], Ty::Void, Repr::Int);
                            b.emit(StmtKind::Eval(refuse));
                            b.terminate(Term::Unreachable);
                        }
                        Ok(())
                    })?;
                    let absent = self.rt_call("ts_layout_key_absent", vec![key], Ty::Void, Repr::Int);
                    self.emit(StmtKind::Eval(absent));
                    self.terminate(Term::Return(Some(Operand::Const(Const::Undef))));
                }
                Ty::Module(_) => {
                    let refuse = self.rt_call("ts_unknown_opaque", vec![], Ty::Void, Repr::Int);
                    self.emit(StmtKind::Eval(refuse));
                    self.terminate(Term::Unreachable);
                }
                // What the runtime lays out answers a name with a method or
                // a property of its prototype, which is not a value this
                // entry can hand over: a run that asks one stops by name.
                other if crate::ty::builtin(other).is_some()
                    || crate::ty::has_own_length(other)
                    || matches!(other, Ty::Map(..) | Ty::Set(_) | Ty::Promise(_) | Ty::Date | Ty::Iter(_) | Ty::Gen(..) | Ty::AsyncGen(_) | Ty::PortEvent(_) | Ty::Error | Ty::Never | Ty::Any) =>
                {
                    let refuse = self.rt_call("ts_unknown_opaque", vec![], Ty::Void, Repr::Int);
                    self.emit(StmtKind::Eval(refuse));
                    self.terminate(Term::Unreachable);
                }
                other => return err(self.file, self.span, format!(
                    "a property of a `{}` read under a name known as the program runs is not built", self.a.show(other))),
            }
            Ok(())
        })();
        let body = std::mem::replace(&mut self.body, Body::new(String::new(), (Ty::Void, Repr::Int)));
        self.swap_in(saved);
        built?;
        Ok(body)
    }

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
        let own_names = prop == "getOwnPropertyNames";
        let prop = if own_names { "keys" } else { prop };
        let Some(arg) = c.arguments.first().and_then(|a| a.as_expression()) else {
            return err(self.file, c.span, format!("`Object.{prop}` takes one argument"));
        };
        let (rv, at, ar) = self.expr(arg)?;
        let o = self.materialise(rv, at.clone(), ar);
        let (o, at) = match at.inner() {
            Ty::Sum(_) if self.a.tagged_members(at.inner()).is_some_and(|ms| crate::api::object::open_object(&ms)) => {
                let of = at.inner().clone();
                (self.open_record(o, &of, c.span)?, Ty::Dict(Arc::new(Ty::Unknown)))
            }
            _ => (o, at),
        };
        // Array indices precede other strings in a record, unlike a Map.
        if let Ty::Dict(v) = at.inner() {
            let v = (**v).clone();
            let rv = match prop {
                "keys" | "values" => {
                    let e = match ty.inner() {
                        Ty::Iter(e) | Ty::Array(e) => (**e).clone(),
                        _ => Ty::Void,
                    };
                    self.runtime_array(&e, prop, c.span)?;
                    let helper = if own_names { "ts_record_own_names" } else if prop == "keys" { "ts_record_keys" } else { self.record_values(&o, &e) };
                    self.rt_call(helper, vec![o], ty.clone(), repr)
                }
                "entries" => {
                    let values = self.record_values(&o, &v);
                    self.zip_entries(o, "ts_record_keys", values, &Ty::Str, &v, c.span)?
                }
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
        // A function's are the properties a program set on it, which the
        // runtime keeps in a table in the order they were set.
        if let Ty::Fn(_) = at.inner() {
            if own_names {
                return err(
                    self.file,
                    c.span,
                    "`Object.getOwnPropertyNames` of a function is not built: node answers \
                     `length` and `name` besides what was set, and `arguments`, `caller` and \
                     `prototype` for a `function`",
                );
            }
            let rv = match prop {
                "keys" => self.rt_call("ts_function_property_keys", vec![o], ty.clone(), repr),
                "values" => self.rt_call("ts_function_property_values", vec![o], ty.clone(), repr),
                _ => self.zip_entries(o, "ts_function_property_keys", "ts_function_property_values", &Ty::Str, &Ty::Any, c.span)?,
            };
            return Ok((rv, ty, repr));
        }
        if prop == "keys"
            && !own_names
            && matches!(
                at.inner(),
                Ty::Unknown
                    | Ty::Sum(_)
                    | Ty::Union(_)
                    | Ty::Array(_)
                    | Ty::Tuple(_)
                    | Ty::TypedArray(_)
                    | Ty::Str
                    | Ty::StrLit(_)
                    | Ty::StrSet(_)
                    | Ty::Null
                    | Ty::Undef
                    | Ty::Void
            )
        {
            let keys = self.own_keys(&o, &at, c.span)?;
            return Ok((RValue::Use(keys), ty, Repr::F64));
        }
        if matches!(prop, "values" | "entries") && !own_names {
            if matches!(at.inner(), Ty::Null | Ty::Undef | Ty::Void) {
                let throws = self.rt_call("ts_keys_of_nothing", vec![], Ty::Array(Arc::new(Ty::Str)), Repr::F64);
                self.emit(StmtKind::Eval(throws));
                let elem = match ty.inner() {
                    Ty::Array(e) => (**e).clone(),
                    _ => Ty::Unknown,
                };
                let er = self.elem_r(&elem);
                return Ok((RValue::Array { elem, elem_repr: er, items: vec![], on_stack: false }, ty, Repr::F64));
            }
            if matches!(at.inner(), Ty::Unknown | Ty::Sum(_) | Ty::Union(_)) {
                let rv = self.enum_unknown_or_union(prop, o, &at, ty.clone(), c.span)?;
                return Ok((rv, ty, Repr::F64));
            }
            if matches!(
                at.inner(),
                Ty::Array(_) | Ty::Str | Ty::StrLit(_) | Ty::StrSet(_) | Ty::TypedArray(_)
            ) {
                let rv = self.enum_indexed(prop, o, &at, ty.clone(), c.span)?;
                return Ok((rv, ty, Repr::F64));
            }
            if let Ty::Class(class) = at.inner().clone() {
                let rv = self.enum_class(prop, &o, &class, ty.clone(), c.span)?;
                return Ok((rv, ty, Repr::F64));
            }
        }
        if let Ty::Class(class) = at.inner()
            && prop == "keys" && !own_names
        {
            let rv = self.class_keys(&o, class, ty.clone(), c.span)?;
            return Ok((rv, ty, Repr::F64));
        }
        if let Ty::Iface(view) = at.inner()
            && prop == "keys" && !own_names
        {
            let rv = self.view_keys(o, *view);
            return Ok((rv, ty, Repr::F64));
        }
        // A view's values are what its table reads under each of the keys
        // the value has, in the value's own order.
        if let Ty::Iface(view) = at.inner()
            && matches!(prop, "values" | "entries") && !own_names
        {
            let rv = self.view_enumeration(prop, o, *view, ty.clone(), c.span)?;
            return Ok((rv, ty, Repr::F64));
        }
        let Ty::Shape(idx) = at.inner().clone() else {
            return err(self.file, 
                c.span,
                format!("`Object.{prop}` over {at} is not supported yet in the MIR builder"),
            );
        };
        let out = self.temp(ty.clone(), Repr::F64);
        let span = c.span;
        self.each_widened(&o, idx, |b, value, layout| {
            if layout != idx && prop != "keys" {
                b.widened_values_fit(prop, idx, layout, &ty, span)?;
            }
            let (rv, _, _) = b.shape_enumeration(prop, &value, layout, ty.clone(), span)?;
            b.emit(StmtKind::Assign(Place::Local(out), rv));
            Ok(())
        })?;
        Ok((RValue::Use(Operand::Copy(Place::Local(out))), ty, Repr::F64))
    }

    /// Whether every value a wider layout in the slot has can be one of the
    /// answer's elements. `tsc` types `Object.values` of a layout by the
    /// layout's own fields, and a wider value's other properties are in the
    /// answer node gives; an element this answer cannot hold is refused here
    /// by name rather than written as a value of a type it is not.
    fn widened_values_fit(&self, prop: &str, slot: u32, layout: u32, ty: &Ty, span: Span) -> R<()> {
        let Ty::Array(elem) = ty.inner() else { return Ok(()) };
        let want = match (prop, elem.inner()) {
            ("entries", Ty::Tuple(parts)) => parts.get(1).cloned().unwrap_or(Ty::Unknown),
            _ => (**elem).clone(),
        };
        let Some((name, got)) = self.wider_misfit(slot, layout, &want) else { return Ok(()) };
        err(self.file, span, widened_misfit(&format!("`Object.{prop}` of"), self.a, slot, layout, &name, &got, ty))
    }

    /// `Object.keys`, `values` or `entries` of a value made at this layout.
    ///
    /// JavaScript's enumeration order is not the order the fields are laid
    /// out in, and a layout values were made in more than one order of
    /// answers in the one this value was.
    fn shape_enumeration(&mut self, prop: &str, o: &Operand, idx: u32, ty: Ty, span: Span) -> R<(RValue, Ty, Repr)> {
        let Some(shape) = self.a.shapes.get(idx as usize).cloned() else {
            return err(self.file, span, "unknown object layout");
        };
        let Some(base) = o.local() else {
            return err(self.file, span, "this object is not supported yet in the MIR builder");
        };
        if shape.ordered {
            return self.logged_enumeration(prop, base, idx, ty, span);
        }
        if shape.key_orders.len() > 1 {
            let out = self.temp(ty.clone(), Repr::F64);
            self.each_key_order(base, idx, |b, entry| {
                let Entry::Declared(keys, _) = entry else {
                    return err(b.file, span, "a layout that keeps what its type does not declare keeps a list");
                };
                let (rv, _, _) = b.layout_enumeration(prop, o, idx, keys, ty.clone(), span)?;
                b.emit(StmtKind::Assign(Place::Local(out), rv));
                Ok(())
            })?;
            return Ok((RValue::Use(Operand::Copy(Place::Local(out))), ty, Repr::F64));
        }
        self.layout_enumeration(prop, o, idx, &shape.keys, ty, span)
    }

    /// `Object.keys` of any value that has properties: a layout's, a class
    /// instance's, a function's, a record's, and a view's, which are those of
    /// the value it holds.
    /// Static property names declared on a class constructor (and optionally
    /// its base chain). Skips private `#` fields, symbols `@@`, and (when
    /// `readable_only` is set) static methods that require `this` binding.
    pub(in crate::build) fn class_static_names(
        &self,
        class: &str,
        own_only: bool,
        readable_only: bool,
    ) -> Vec<String> {
        let mut names = Vec::new();
        let mut seen: std::collections::HashSet<String> = std::collections::HashSet::new();
        let mut cur = Some(class.to_string());
        while let Some(c) = cur {
            if self.a.shape_classes.contains(&c) || self.a.unbuilt_classes.contains(&c) {
                break;
            }
            let Some(info) = self.a.classes.get(&c) else { break };
            for f in &info.statics {
                if !f.name.starts_with('#') && !f.name.starts_with("@@") && seen.insert(f.name.clone()) {
                    names.push(f.name.clone());
                }
            }
            for g in info.static_getters.keys() {
                if !g.starts_with('#') && !g.starts_with("@@") && seen.insert(g.clone()) {
                    names.push(g.clone());
                }
            }
            for (m, key) in &info.static_methods {
                if m.starts_with('#') || m.starts_with("@@") {
                    continue;
                }
                if readable_only
                    && !self.a.fns.get(key).is_some_and(|sig| sig.receiver.is_none())
                {
                    continue;
                }
                if seen.insert(m.clone()) {
                    names.push(m.clone());
                }
            }
            if own_only {
                break;
            }
            cur = info.base.clone();
        }
        names
    }

    pub(in crate::build) fn own_keys(&mut self, o: &Operand, ty: &Ty, span: Span) -> R<Operand> {
        let names = Ty::Array(Arc::new(Ty::Str));
        let rv = match ty.inner() {
            Ty::Shape(idx) => return self.shape_keys(o, *idx, span),
            Ty::Class(class) => {
                let class = class.clone();
                self.class_keys(o, &class, names.clone(), span)?
            }
            Ty::Iface(view) => self.view_keys(o.clone(), *view),
            Ty::Fn(sig) => {
                let own_static_fields: Vec<String> = crate::infer::class_constructed(sig)
                    .and_then(|c| self.a.classes.get(&c))
                    .map(|info| {
                        info.statics
                            .iter()
                            .filter(|f| !f.name.starts_with('#') && !f.name.starts_with("@@"))
                            .map(|f| f.name.clone())
                            .collect()
                    })
                    .unwrap_or_default();
                let dyn_keys = self.rt_call("ts_function_property_keys", vec![o.clone()], names.clone(), Repr::F64);
                if own_static_fields.is_empty() {
                    dyn_keys
                } else {
                    let out = self.into_temp(dyn_keys, names.clone(), Repr::F64);
                    for sname in own_static_fields {
                        let k = Operand::Const(Const::Str(self.intern(&sname)));
                        self.push_array(&out, k, &Ty::Str, Repr::F64);
                    }
                    RValue::Use(out)
                }
            }
            Ty::Dict(_) => self.rt_call("ts_record_keys", vec![o.clone()], names.clone(), Repr::F64),
            Ty::Module(crate::loader::Dep::Builtin("globalThis")) => {
                let rec = self.global_record(&Ty::Unknown)?;
                self.rt_call("ts_record_keys", vec![rec], names.clone(), Repr::F64)
            }
            Ty::Module(crate::loader::Dep::Builtin(module)) => {
                let mut seen: HashSet<&str> = HashSet::default();
                let mut items: Vec<Operand> = Vec::new();
                for m in crate::api::all().filter(|m| m.surface == *module && !m.is_setter) {
                    if !m.name.starts_with("@@") && seen.insert(m.name) {
                        items.push(Operand::Const(Const::Str(self.intern(m.name))));
                    }
                }
                RValue::Array { elem: Ty::Str, elem_repr: Repr::F64, items, on_stack: false }
            }
            Ty::Module(crate::loader::Dep::File(f))
            | Ty::Module(crate::loader::Dep::Napi(_, f)) => {
                let mut keys: Vec<String> = self
                    .a
                    .exports
                    .get(*f as usize)
                    .map(|e| e.keys().filter(|k| !k.starts_with("@@")).cloned().collect())
                    .unwrap_or_default();
                keys.sort();
                let items: Vec<Operand> = keys
                    .into_iter()
                    .map(|k| Operand::Const(Const::Str(self.intern(&k))))
                    .collect();
                RValue::Array { elem: Ty::Str, elem_repr: Repr::F64, items, on_stack: false }
            }
            // An array's own properties are its indices, as strings, and so
            // are a typed array's, a tuple's and a string's.
            Ty::Array(_) | Ty::TypedArray(_) | Ty::Str | Ty::StrLit(_) | Ty::StrSet(_) => {
                let length = self.into_temp(RValue::Len(o.clone()), Ty::Num, Repr::Int);
                self.rt_call("ts_index_keys", vec![length], names.clone(), Repr::F64)
            }
            Ty::Tuple(parts) => {
                let length = Operand::Const(Const::Int(parts.len() as i64));
                self.rt_call("ts_index_keys", vec![length], names.clone(), Repr::F64)
            }
            // A value that is one of several is asked which, and answers as
            // that one does.
            Ty::Sum(_) | Ty::Union(_) | Ty::Unknown => {
                let whole = o.clone();
                let of = ty.inner().clone();
                let (rv, _, _) = self.dispatch_members(o.clone(), ty.inner(), names.clone(), Repr::F64, span, |b, member, mt| {
                    if mt == Ty::Described {
                        let (rv, t, r) = b.convert(RValue::Use(whole.clone()), of.clone(), Repr::F64, &Ty::Unknown, Repr::F64);
                        let cell = b.materialise(rv, t, r);
                        let fields = b.boxed_fields(&cell);
                        let given = b.into_temp(
                            RValue::Binary(BinOp::Ne, fields.clone(), Operand::Const(Const::Undef)),
                            Ty::Bool,
                            Repr::Int,
                        );
                        let out = b.temp(Ty::Array(Arc::new(Ty::Str)), Repr::F64);
                        let (hit, empty, done) = (b.fresh(), b.fresh(), b.fresh());
                        b.terminate(Term::If { cond: given, then: hit, else_: empty });
                        b.start(hit);
                        let keys = b.rt_call("ts_record_keys", vec![fields], Ty::Array(Arc::new(Ty::Str)), Repr::F64);
                        b.emit(StmtKind::Assign(Place::Local(out), keys));
                        b.terminate(Term::Goto(done));
                        b.start(empty);
                        let none = b.rt_call("ts_index_keys", vec![Operand::Const(Const::Int(0))], Ty::Array(Arc::new(Ty::Str)), Repr::F64);
                        b.emit(StmtKind::Assign(Place::Local(out), none));
                        b.terminate(Term::Goto(done));
                        b.start(done);
                        return Ok((RValue::Use(Operand::Copy(Place::Local(out))), Ty::Array(Arc::new(Ty::Str)), Repr::F64));
                    }
                    let keys = b.own_keys(&member, &mt, span)?;
                    Ok((RValue::Use(keys), Ty::Array(Arc::new(Ty::Str)), Repr::F64))
                })?;
                rv
            }
            // `Object.keys(null)` is node's `TypeError`, in node's words.
            Ty::Null | Ty::Undef | Ty::Void => self.rt_call("ts_keys_of_nothing", vec![], names.clone(), Repr::F64),
            // What the runtime lays out, a `Map`, a `Headers`, a `Date`,
            // keeps what it holds behind its methods and has no property of
            // its own to list, which is what node answers for each.
            other if crate::ty::builtin(other).is_some()
                || matches!(other, Ty::Map(..) | Ty::Set(_) | Ty::Promise(_) | Ty::Date | Ty::Iter(_) | Ty::Gen(..) | Ty::AsyncGen(_) | Ty::PortEvent(_) | Ty::Num | Ty::Bool | Ty::BigInt | Ty::Error | Ty::Never | Ty::Any) =>
            {
                self.rt_call("ts_index_keys", vec![Operand::Const(Const::Int(0))], names.clone(), Repr::F64)
            }
            other => return err(self.file, span, format!("the own properties of a `{}` are not built", self.a.show(other))),
        };
        Ok(self.into_temp(rv, names, Repr::F64))
    }

    /// `Object.keys` of a layout's value, whichever layout it was made at, in
    /// whichever of its orders and with whichever of its properties it has,
    /// which is what `for...in` walks as well.
    pub(in crate::build) fn shape_keys(&mut self, o: &Operand, idx: u32, span: Span) -> R<Operand> {
        let ty = Ty::Array(Arc::new(Ty::Str));
        let out = self.temp(ty.clone(), Repr::F64);
        self.each_widened(o, idx, |b, value, layout| {
            let (rv, _, _) = b.shape_enumeration("keys", &value, layout, ty.clone(), span)?;
            b.emit(StmtKind::Assign(Place::Local(out), rv));
            Ok(())
        })?;
        Ok(Operand::Copy(Place::Local(out)))
    }

    fn view_enumeration(&mut self, prop: &str, o: Operand, view: u32, ty: Ty, span: Span) -> R<RValue> {
        let Ty::Array(elem) = ty.inner() else {
            return err(self.file, span, format!("`Object.{prop}` should produce an array"));
        };
        let elem = (**elem).clone();
        let pair = match (prop, elem.inner()) {
            ("entries", Ty::Tuple(parts)) => {
                let Some(&tshape) = self.a.tuple_shape.get(parts.as_slice()) else {
                    return err(self.file, span, "this tuple type has no layout");
                };
                Some((tshape, parts.get(1).cloned().unwrap_or(Ty::Unknown)))
            }
            ("entries", _) => return err(self.file, span, "`Object.entries` should produce pairs"),
            _ => None,
        };
        let want = pair.as_ref().map_or(&elem, |(_, v)| v).clone();
        let names = self.view_keys(o.clone(), view);
        let names = self.into_temp(names, Ty::Array(Arc::new(Ty::Str)), Repr::F64);
        let base = names.local().expect("a temporary is a local");
        let arr = self.into_temp(
            RValue::Array { elem: elem.clone(), elem_repr: Repr::F64, items: vec![], on_stack: false },
            ty.clone(),
            Repr::F64,
        );
        self.each_index(&names, |b, index| {
            let key = b.into_temp(RValue::Load(Place::Index { base, index: Box::new(index) }), Ty::Str, Repr::F64);
            let value = b.view_index_get(o.clone(), view, key.clone());
            let value = b.into_temp(value, Ty::Unknown, Repr::F64);
            let held = if matches!(want, Ty::Unknown | Ty::Any) {
                value
            } else {
                b.narrowed_slot(RValue::Use(value), &want, Repr::F64)?
            };
            let item = match &pair {
                Some((tshape, _)) => b.into_temp(RValue::tuple(*tshape, vec![key, held]), elem.clone(), Repr::F64),
                None => held,
            };
            b.push_onto(&arr, item, &elem);
            Ok(())
        })?;
        Ok(RValue::Use(arr))
    }

    /// `Object.keys`, `values` or `entries` of an `ordered` layout's value,
    /// a property at a time in the order its list gives, every one of which
    /// the value has.
    fn logged_enumeration(&mut self, prop: &str, base: LocalId, idx: u32, ty: Ty, span: Span) -> R<(RValue, Ty, Repr)> {
        let Ty::Array(elem) = ty.inner().clone() else {
            return err(self.file, span, format!("`Object.{prop}` should produce an array"));
        };
        let elem = (*elem).clone();
        let pair = match (prop, elem.inner()) {
            ("entries", Ty::Tuple(parts)) => {
                let Some(&tshape) = self.a.tuple_shape.get(parts.as_slice()) else {
                    return err(self.file, span, "this tuple type has no layout");
                };
                Some((tshape, parts.get(1).cloned().unwrap_or(Ty::Num)))
            }
            ("entries", _) => return err(self.file, span, "`Object.entries` should produce pairs"),
            ("keys" | "values", _) => None,
            (other, _) => return err(self.file, span, format!("`Object.{other}` is not supported yet in the MIR builder")),
        };
        let fields = self.a.shapes[idx as usize].fields.clone();
        let arr = self.into_temp(
            RValue::Array { elem: elem.clone(), elem_repr: Repr::F64, items: vec![], on_stack: false },
            ty.clone(),
            Repr::F64,
        );
        let owner = FieldOwner::Shape(idx);
        self.each_key_order(base, idx, |b, entry| {
            let want = pair.as_ref().map_or(&elem, |(_, v)| v).clone();
            let (name, value) = match entry {
                Entry::Declared(keys, _) => {
                    let [key] = keys else { return err(b.file, span, "a list names one property a turn") };
                    let Some(i) = fields.iter().position(|f| &f.name == key) else { return Ok(()) };
                    let f = &fields[i];
                    // A property behind an accessor is listed once, under its
                    // own name, and its value is what the getter answers.
                    if let Some((getter, property)) = crate::infer::accessor_half(&f.name) {
                        let sh = &b.a.shapes[idx as usize];
                        if !getter && sh.accessor(true, property).is_some() {
                            return Ok(());
                        }
                        let answer = sh.accessor(true, property).map(|(_, sig)| sig.ret.clone());
                        let name = Operand::Const(Const::Str(b.intern(property)));
                        let value = match (prop, answer) {
                            ("keys", _) => None,
                            (_, Some(answer)) => {
                                let (rv, t, r) = b.member_value(Operand::Copy(Place::Local(base)), &Ty::Shape(idx), property, &answer)?;
                                let (rv, _, _) = b.convert(rv, t, r, &want, Repr::F64);
                                Some(b.materialise(rv, want.clone(), Repr::F64))
                            }
                            (_, None) => Some(Operand::Const(Const::Undef)),
                        };
                        (name, value)
                    } else if prop == "keys" {
                        let name = Operand::Const(Const::Str(b.intern(&f.name)));
                        (name, None)
                    } else {
                        let name = Operand::Const(Const::Str(b.intern(&f.name)));
                        let load = RValue::Load(Place::Field { base, index: i as u32, owner: owner.clone() });
                        let (conv, _, _) = b.convert(load, f.ty.clone(), f.repr, &want, Repr::F64);
                        (name, Some(b.materialise(conv, want, Repr::F64)))
                    }
                }
                Entry::Other { key, .. } if prop == "keys" => (key, None),
                // The answer's elements are the types the layout declares,
                // which is all the checker had to go by, so a value past
                // them is read as one of those the way an assertion reads
                // it and stops where it is none of them.
                Entry::Other { key, value } => {
                    let held = if matches!(want, Ty::Unknown | Ty::Any) {
                        value
                    } else {
                        b.narrowed_slot(RValue::Use(value), &want, Repr::F64)?
                    };
                    (key, Some(held))
                }
            };
            let item = match (value, &pair) {
                (None, _) => name,
                (Some(v), Some((tshape, _))) => b.into_temp(RValue::tuple(*tshape, vec![name, v]), elem.clone(), Repr::F64),
                (Some(v), None) => v,
            };
            b.push_onto(&arr, item, &elem);
            Ok(())
        })?;
        Ok((RValue::Use(arr), ty, Repr::F64))
    }

    /// `Object.keys`, `values` or `entries` of a layout, in one of its orders.
    fn layout_enumeration(
        &mut self,
        prop: &str,
        o: &Operand,
        idx: u32,
        keys: &[String],
        ty: Ty,
        span: Span,
    ) -> R<(RValue, Ty, Repr)> {
        let Some(shape) = self.a.shapes.get(idx as usize).cloned() else {
            return err(self.file, span, "unknown object layout");
        };
        let order: Vec<usize> = keys
            .iter()
            .filter_map(|k| shape.fields.iter().position(|f| &f.name == k))
            .collect();
        // An accessor is one property under its own name, whichever halves
        // it has, standing where the first of them was written.
        if shape.holds_accessors() {
            if prop != "keys" {
                return err(self.file, span, format!("`Object.{prop}` of an object with accessors is not built yet: each value would be a call of its getter"));
            }
            let mut fields = shape.fields.clone();
            let mut order = order;
            order.retain(|&i| match crate::infer::accessor_half(&shape.fields[i].name) {
                Some((false, name)) => shape.accessor(true, name).is_none(),
                _ => true,
            });
            for field in &mut fields {
                if let Some((_, name)) = crate::infer::accessor_half(&field.name) {
                    field.name = name.to_string();
                }
            }
            let rv = self.layout_keys(o, FieldOwner::Shape(idx), &order, &fields, ty.clone(), span)?;
            return Ok((rv, ty, Repr::F64));
        }
        if prop == "keys" {
            let rv = self.layout_keys(o, FieldOwner::Shape(idx), &order, &shape.fields, ty.clone(), span)?;
            return Ok((rv, ty, Repr::F64));
        }
        let Some(base) = o.local() else {
            return err(self.file, span, "this object is not supported yet in the MIR builder");
        };
        let Ty::Array(elem) = ty.inner().clone() else {
            return err(self.file, span, format!("`Object.{prop}` should produce an array"));
        };
        let elem = (*elem).clone();
        match prop {
            "values" => {
                // A property the object never had contributes no value, the
                // same way it contributes no key.
                let owner = FieldOwner::Shape(idx);
                if self.presence_of(&owner).is_some() {
                    let arr = self.into_temp(
                        RValue::Array { elem: elem.clone(), elem_repr: Repr::F64, items: vec![], on_stack: false },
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
                Ok((RValue::Array { elem, elem_repr: Repr::F64, items, on_stack: false }, ty, Repr::F64))
            }
            "entries" => {
                let Ty::Tuple(parts) = elem.inner().clone() else {
                    return err(self.file, span, "`Object.entries` should produce pairs");
                };
                let Some(&tshape) = self.a.tuple_shape.get(parts.as_slice()) else {
                    return err(self.file, span, "this tuple type has no layout");
                };
                let vty = parts.get(1).cloned().unwrap_or(Ty::Num);
                // Absent is absent here too, and a pair is built only for a
                // property the object has.
                let owner = FieldOwner::Shape(idx);
                if self.presence_of(&owner).is_some() {
                    let arr = self.into_temp(
                        RValue::Array { elem: elem.clone(), elem_repr: Repr::F64, items: vec![], on_stack: false },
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
                Ok((RValue::Array { elem, elem_repr: Repr::F64, items, on_stack: false }, ty, Repr::F64))
            }
            other => err(self.file, 
                span,
                format!("`Object.{other}` is not supported yet in the MIR builder"),
            ),
        }
    }

    // Whether a property key is `name`: settled here for a key the source
    // wrote, which interning makes the same string number, and asked of the
    // runtime for one it computes.
    fn key_is(&mut self, key: &Operand, name: &str) -> Operand {
        let id = self.intern(name);
        if let Operand::Const(Const::Str(k)) = key {
            return Operand::Const(Const::Bool(*k == id));
        }
        let rv = self.rt_call("ts_str_eq", vec![key.clone(), Operand::Const(Const::Str(id))], Ty::Bool, Repr::Int);
        self.into_temp(rv, Ty::Bool, Repr::Int)
    }

    /// Dispatch a `Ty::Str` key against `entries` keyed by property name.
    ///
    /// When `entries.len() >= 3` and the names span at least two distinct UTF-16
    /// lengths, switches on `ts_str_u16_len(key)` before testing only the entries
    /// of that exact length with `ts_str_eq`. Each matching `on_hit` closure must
    /// terminate its current block; on return the builder is positioned in the
    /// unterminated miss block reached when no entry matches.
    fn switch_str_key<T>(
        &mut self,
        key: &Operand,
        entries: Vec<(String, T)>,
        mut on_hit: impl FnMut(&mut Self, T) -> R<()>,
    ) -> R<()> {
        if entries.is_empty() {
            return Ok(());
        }
        if entries.len() >= 3 && !matches!(key, Operand::Const(Const::Str(_))) {
            let mut buckets: std::collections::BTreeMap<i64, Vec<(String, T)>> =
                std::collections::BTreeMap::new();
            for (name, value) in entries {
                let len = name.encode_utf16().count() as i64;
                buckets.entry(len).or_default().push((name, value));
            }
            if buckets.len() >= 2 {
                let len_rv = self.rt_call("ts_str_u16_len", vec![key.clone()], Ty::Num, Repr::Int);
                let key_len = self.into_temp(len_rv, Ty::Num, Repr::Int);
                let miss_bb = self.fresh();
                let mut arms: Vec<(Const, BlockId)> = Vec::with_capacity(buckets.len());
                let mut groups: Vec<(BlockId, Vec<(String, T)>)> = Vec::with_capacity(buckets.len());
                for (len, group) in buckets {
                    let len_bb = self.fresh();
                    arms.push((Const::Int(len), len_bb));
                    groups.push((len_bb, group));
                }
                self.terminate(Term::Switch { scrutinee: key_len, arms, default: miss_bb });
                for (len_bb, group) in groups {
                    self.start(len_bb);
                    let last_idx = group.len() - 1;
                    for (idx, (name, value)) in group.into_iter().enumerate() {
                        let cond = self.key_is(key, &name);
                        let hit = self.fresh();
                        let on_miss = if idx == last_idx { miss_bb } else { self.fresh() };
                        self.terminate(Term::If { cond, then: hit, else_: on_miss });
                        self.start(hit);
                        on_hit(self, value)?;
                        if idx != last_idx {
                            self.start(on_miss);
                        }
                    }
                }
                self.start(miss_bb);
                return Ok(());
            }
            for (_, group) in buckets {
                for (name, value) in group {
                    let cond = self.key_is(key, &name);
                    let (hit, next) = (self.fresh(), self.fresh());
                    self.terminate(Term::If { cond, then: hit, else_: next });
                    self.start(hit);
                    on_hit(self, value)?;
                    self.start(next);
                }
            }
            return Ok(());
        }
        for (name, value) in entries {
            let cond = self.key_is(key, &name);
            let (hit, next) = (self.fresh(), self.fresh());
            self.terminate(Term::If { cond, then: hit, else_: next });
            self.start(hit);
            on_hit(self, value)?;
            self.start(next);
        }
        Ok(())
    }

    /// Cached per-layout own-property predicate `ts.shape.own_has.<shape>`
    /// checking ONLY `shape`'s own fields and its own overflow rest record (no
    /// `each_widened` expansion and no inherited `Object.prototype` checks), so
    /// widened shapes dispatch in O(1) per arm instead of inlining every wider
    /// layout's fields into every narrower shape's `property_has_getter`.
    fn shape_own_has_getter(&mut self, shape: u32) -> R<String> {
        if let Some(name) = self.shape_own_has.get(&shape) {
            return Ok(name.clone());
        }
        let name = format!("ts.shape.own_has.{shape}");
        self.shape_own_has.insert(shape, name.clone());
        let saved = self.swap_out();
        let saved_unwind_entry = std::mem::take(&mut self.unwind_entry);
        self.body = Body::new(name.clone(), (Ty::Bool, Repr::Int));
        self.body.small = true;
        let obj_l = self.body.new_local(Ty::Shape(shape), Repr::F64, None);
        let key_l = self.body.new_local(Ty::Str, Repr::F64, None);
        self.body.params.extend([obj_l, key_l]);
        let entry = self.fresh();
        self.start_entry(entry);
        let key = Operand::Copy(Place::Local(key_l));
        let held = self.a.shapes[shape as usize].clone();
        let mut seen_names: HashSet<&str> = HashSet::default();
        let mut entries: Vec<(String, u32)> = Vec::new();
        for (i, field) in held.fields.iter().enumerate() {
            if field.name.starts_with("@@") {
                continue;
            }
            let prop_name = match crate::infer::accessor_half(&field.name) {
                Some((_, name)) => name,
                None => field.name.as_str(),
            };
            if prop_name.starts_with("@@") || !seen_names.insert(prop_name) {
                continue;
            }
            entries.push((prop_name.to_string(), i as u32));
        }
        let built = self.switch_str_key(&key, entries, |b, field_idx| {
            let present = b
                .is_present(obj_l, &FieldOwner::Shape(shape), field_idx)
                .unwrap_or(Operand::Const(Const::Bool(true)));
            b.terminate(Term::Return(Some(present)));
            Ok(())
        });
        if built.is_ok() {
            if let Some(rest_slot) = crate::infer::shape_rest_slot(self.a, shape) {
                let held_rest = crate::infer::rest_ty();
                let rest = self.into_temp(
                    RValue::Load(Place::Field {
                        base: obj_l,
                        index: rest_slot,
                        owner: FieldOwner::Shape(shape),
                    }),
                    held_rest.clone(),
                    Repr::F64,
                );
                let has = self.into_temp(
                    RValue::Binary(BinOp::Ne, rest.clone(), Operand::Const(Const::Undef)),
                    Ty::Bool,
                    Repr::Int,
                );
                let (look, none) = (self.fresh(), self.fresh());
                self.terminate(Term::If { cond: has, then: look, else_: none });
                self.start(look);
                let record_ty = held_rest.inner().clone();
                let (record_rv, _, _) =
                    self.convert(RValue::Use(rest), held_rest, Repr::F64, &record_ty, Repr::F64);
                let record = self.into_temp(record_rv, record_ty, Repr::F64);
                let slot = self.rt_call_args("ts_map_slot_str", vec![record, key.clone()]);
                self.used_rt.insert("ts_map_slot_str");
                let slot = self.into_temp(slot, Ty::Undef, Repr::F64);
                let found = self.into_temp(
                    RValue::Binary(BinOp::Ne, slot, Operand::Const(Const::Undef)),
                    Ty::Bool,
                    Repr::Int,
                );
                self.terminate(Term::Return(Some(found)));
                self.start(none);
            }
            self.terminate(Term::Return(Some(Operand::Const(Const::Bool(false)))));
        }
        let body = std::mem::replace(&mut self.body, Body::new(String::new(), (Ty::Void, Repr::Int)));
        self.unwind_entry = saved_unwind_entry;
        self.swap_in(saved);
        built?;
        self.extra.push(body);
        Ok(name)
    }

    pub(in crate::build) fn object_has_property(
        &mut self,
        object: Operand,
        ty: &Ty,
        key: Operand,
        inherited: bool,
    ) -> R<RValue> {
        if let Ty::Iface(view) = ty.inner() {
            return Ok(self.view_index_has(object, *view, key, inherited));
        }
        if matches!(ty.inner(), Ty::Union(_) | Ty::Sum(_) | Ty::Unknown) {
            return self.union_has_property(object, ty, key, inherited);
        }
        let out = self.temp(Ty::Bool, Repr::Int);
        let join = self.fresh();
        let fallback = self.fresh();
        let prototype = match ty.inner() {
            Ty::Fn(sig) => {
                if let Some(class) = crate::infer::class_constructed(sig) {
                    let entries: Vec<(String, ())> = self
                        .class_static_names(&class, !inherited, false)
                        .into_iter()
                        .map(|n| (n, ()))
                        .collect();
                    self.switch_str_key(&key, entries, |b, ()| {
                        b.emit(StmtKind::Assign(Place::Local(out), RValue::Use(Operand::Const(Const::Bool(true)))));
                        b.terminate(Term::Goto(join));
                        Ok(())
                    })?;
                }
                if !inherited {
                    let has = self.rt_call("ts_function_property_has", vec![object, key], Ty::Bool, Repr::Int);
                    self.emit(StmtKind::Assign(Place::Local(out), has));
                    self.terminate(Term::Goto(join));
                    self.start(join);
                    return Ok(RValue::Use(Operand::Copy(Place::Local(out))));
                }
                let rv = self.rt_call("ts_function_property_query", vec![object, key.clone()], Ty::Num, Repr::Int);
                let answer = self.into_temp(rv, Ty::Num, Repr::Int);
                let cond = self.into_temp(RValue::Binary(BinOp::Ge, answer.clone(), Operand::Const(Const::Int(0))), Ty::Bool, Repr::Int);
                let known = self.fresh();
                self.terminate(Term::If { cond, then: known, else_: fallback });
                self.start(known);
                self.emit(StmtKind::Assign(Place::Local(out), RValue::Binary(BinOp::Ne, answer, Operand::Const(Const::Int(0)))));
                self.terminate(Term::Goto(join));
                self.start(fallback);
                Operand::Const(Const::Bool(true))
            }
            Ty::Module(crate::loader::Dep::Builtin("globalThis")) => {
                let rec = self.global_record(&Ty::Unknown)?;
                let has = self.rt_call("ts_map_has_str", vec![rec, key.clone()], Ty::Bool, Repr::Int);
                let cond = self.into_temp(has, Ty::Bool, Repr::Int);
                let found = self.fresh();
                self.terminate(Term::If { cond, then: found, else_: fallback });
                self.start(found);
                self.emit(StmtKind::Assign(Place::Local(out), RValue::Use(Operand::Const(Const::Bool(true)))));
                self.terminate(Term::Goto(join));
                self.start(fallback);
                Operand::Const(Const::Bool(true))
            }
            Ty::Module(crate::loader::Dep::Builtin(module)) => {
                let mut seen: HashSet<String> = HashSet::default();
                let mut entries: Vec<(String, ())> = Vec::new();
                for m in crate::api::all().filter(|m| m.surface == *module) {
                    if seen.insert(m.name.to_string()) {
                        entries.push((m.name.to_string(), ()));
                    }
                }
                for (_, classes) in crate::api::MODULE_CLASSES.iter().filter(|(s, _)| *s == *module) {
                    for &c in *classes {
                        if seen.insert(c.to_string()) {
                            entries.push((c.to_string(), ()));
                        }
                    }
                }
                if let Some(overlay) = self.a.overlay_names.get(*module) {
                    let mut extra: Vec<&String> = overlay.iter().collect();
                    extra.sort();
                    for name in extra {
                        if seen.insert(name.clone()) {
                            entries.push((name.clone(), ()));
                        }
                    }
                }
                self.switch_str_key(&key, entries, |b, ()| {
                    b.emit(StmtKind::Assign(Place::Local(out), RValue::Use(Operand::Const(Const::Bool(true)))));
                    b.terminate(Term::Goto(join));
                    Ok(())
                })?;
                self.terminate(Term::Goto(fallback));
                self.start(fallback);
                Operand::Const(Const::Bool(true))
            }
            Ty::Module(crate::loader::Dep::File(f))
            | Ty::Module(crate::loader::Dep::Napi(_, f)) => {
                let mut names: Vec<String> = self
                    .a
                    .exports
                    .get(*f as usize)
                    .map(|e| e.keys().cloned().collect())
                    .unwrap_or_default();
                names.sort();
                let entries: Vec<(String, ())> = names.into_iter().map(|n| (n, ())).collect();
                self.switch_str_key(&key, entries, |b, ()| {
                    b.emit(StmtKind::Assign(Place::Local(out), RValue::Use(Operand::Const(Const::Bool(true)))));
                    b.terminate(Term::Goto(join));
                    Ok(())
                })?;
                self.terminate(Term::Goto(fallback));
                self.start(fallback);
                Operand::Const(Const::Bool(false))
            }
            Ty::Module(_) => {
                let refuse = self.rt_call("ts_unknown_opaque", vec![], Ty::Void, Repr::Int);
                self.emit(StmtKind::Eval(refuse));
                self.terminate(Term::Unreachable);
                self.start(fallback);
                Operand::Const(Const::Bool(false))
            }
            Ty::Dict(_) => {
                // Asked of the entries rather than the index, which leaves out
                // a name a document gave a value the record does not hold.
                let has = self.rt_call("ts_map_has_str", vec![object.clone(), key.clone()], Ty::Bool, Repr::Int);
                let cond = self.into_temp(has, Ty::Bool, Repr::Int);
                let found = self.fresh();
                self.terminate(Term::If { cond, then: found, else_: fallback });
                self.start(found);
                self.emit(StmtKind::Assign(Place::Local(out), RValue::Use(Operand::Const(Const::Bool(true)))));
                self.terminate(Term::Goto(join));
                self.start(fallback);
                if inherited {
                    let proto_rv = self.rt_call("ts_map_proto_has", vec![object.clone(), key.clone()], Ty::Num, Repr::Int);
                    let proto_ans = self.into_temp(proto_rv, Ty::Num, Repr::Int);
                    let has_custom = self.into_temp(
                        RValue::Binary(BinOp::Ge, proto_ans.clone(), Operand::Const(Const::Int(0))),
                        Ty::Bool,
                        Repr::Int,
                    );
                    let (custom_bb, default_bb) = (self.fresh(), self.fresh());
                    self.terminate(Term::If { cond: has_custom, then: custom_bb, else_: default_bb });
                    self.start(custom_bb);
                    let custom_hit = self.into_temp(
                        RValue::Binary(BinOp::Ne, proto_ans, Operand::Const(Const::Int(0))),
                        Ty::Bool,
                        Repr::Int,
                    );
                    self.emit(StmtKind::Assign(Place::Local(out), RValue::Use(custom_hit)));
                    self.terminate(Term::Goto(join));
                    self.start(default_bb);
                    let rv = self.rt_call("ts_map_is_null_proto", vec![object], Ty::Bool, Repr::Int);
                    let null_proto = self.into_temp(rv, Ty::Bool, Repr::Int);
                    self.into_temp(RValue::Binary(BinOp::Eq, null_proto, Operand::Const(Const::Bool(false))), Ty::Bool, Repr::Int)
                } else {
                    Operand::Const(Const::Bool(false))
                }
            }
            Ty::Shape(idx) => 'layout: {
                let shape = self.a.shapes[*idx as usize].clone();
                let Some(base) = object.local() else {
                    return err(self.file, self.span, "property checks need an object local");
                };
                // A wider layout held in this slot has its own properties
                // and keeps which of them it has at its own offsets, so
                // the question is asked of the layout the value was made at.
                if self.a.widened.get(idx).is_some_and(|wider| wider.iter().any(|w| w != idx)) {
                    let own = self.temp(Ty::Bool, Repr::Int);
                    self.emit(StmtKind::Assign(Place::Local(own), RValue::Use(Operand::Const(Const::Bool(false)))));
                    self.each_widened(&object, *idx, |b, at, layout| {
                        let helper = b.shape_own_has_getter(layout)?;
                        let call = b.user_call(helper, vec![at, key.clone()], Ty::Bool, Repr::Int);
                        b.emit(StmtKind::Assign(Place::Local(own), call));
                        Ok(())
                    })?;
                    let has = self.fresh();
                    self.terminate(Term::If { cond: Operand::Copy(Place::Local(own)), then: has, else_: fallback });
                    self.start(has);
                    self.emit(StmtKind::Assign(Place::Local(out), RValue::Use(Operand::Const(Const::Bool(true)))));
                    self.terminate(Term::Goto(join));
                    self.start(fallback);
                    break 'layout Operand::Const(Const::Bool(inherited && !shape.null_proto));
                }
                let mut seen_names: HashSet<&str> = HashSet::default();
                let mut entries: Vec<(String, u32)> = Vec::new();
                for (i, field) in shape.fields.iter().enumerate() {
                    if field.name.starts_with("@@") {
                        continue;
                    }
                    let prop_name = match crate::infer::accessor_half(&field.name) {
                        Some((_, name)) => name,
                        None => field.name.as_str(),
                    };
                    if prop_name.starts_with("@@") || !seen_names.insert(prop_name) {
                        continue;
                    }
                    entries.push((prop_name.to_string(), i as u32));
                }
                self.switch_str_key(&key, entries, |b, field_idx| {
                    let present = b
                        .is_present(base, &FieldOwner::Shape(*idx), field_idx)
                        .unwrap_or(Operand::Const(Const::Bool(true)));
                    let own = b.fresh();
                    b.terminate(Term::If { cond: present, then: own, else_: fallback });
                    b.start(own);
                    b.emit(StmtKind::Assign(Place::Local(out), RValue::Use(Operand::Const(Const::Bool(true)))));
                    b.terminate(Term::Goto(join));
                    Ok(())
                })?;
                // A name the layout does not declare is one the value may
                // still have, where it was read out of a document.
                if self.may_hold_rest(*idx) {
                    let held = self.rest_entry(&object, *idx, key.clone())?;
                    let own = self.fresh();
                    self.terminate(Term::If { cond: held, then: own, else_: fallback });
                    self.start(own);
                    self.emit(StmtKind::Assign(Place::Local(out), RValue::Use(Operand::Const(Const::Bool(true)))));
                    self.terminate(Term::Goto(join));
                } else {
                    self.terminate(Term::Goto(fallback));
                }
                self.start(fallback);
                Operand::Const(Const::Bool(inherited && !shape.null_proto))
            }
            // A class's own properties are its fields, each of which a value
            // has or has not, and a class below it may declare more.
            Ty::Class(class) => {
                let class = class.clone();
                let Some(base) = object.local() else {
                    return err(self.file, self.span, "property checks need an object local");
                };
                self.each_class_layout(&object, &class, inherited, |b, held| {
                    let owner = FieldOwner::Class(held.to_string());
                    let mut seen: HashSet<String> = HashSet::default();
                    let mut entries: Vec<(String, Option<u32>)> = Vec::new();
                    for (i, field) in b.a.classes[held].fields.iter().enumerate() {
                        if field.name.starts_with('#') || field.name.starts_with("@@") {
                            continue;
                        }
                        if seen.insert(field.name.clone()) {
                            entries.push((field.name.clone(), Some(i as u32)));
                        }
                    }
                    // What the class's prototype chain holds, which `in`
                    // reads and the own-property half does not.
                    if inherited {
                        for name in b.class_proto_names(held) {
                            if seen.insert(name.clone()) {
                                entries.push((name, None));
                            }
                        }
                    }
                    b.switch_str_key(&key, entries, |b, field_idx| {
                        if let Some(i) = field_idx {
                            let present = b
                                .is_present(base, &owner, i)
                                .unwrap_or(Operand::Const(Const::Bool(true)));
                            let own = b.fresh();
                            b.terminate(Term::If { cond: present, then: own, else_: fallback });
                            b.start(own);
                            b.emit(StmtKind::Assign(Place::Local(out), RValue::Use(Operand::Const(Const::Bool(true)))));
                            b.terminate(Term::Goto(join));
                        } else {
                            b.emit(StmtKind::Assign(Place::Local(out), RValue::Use(Operand::Const(Const::Bool(true)))));
                            b.terminate(Term::Goto(join));
                        }
                        Ok(())
                    })?;
                    Ok(())
                })?;
                if crate::infer::class_rest_slot(self.a, &class).is_some() {
                    let held = self.class_rest_has(&object, &class, key.clone())?;
                    let (own, after_rest) = (self.fresh(), self.fresh());
                    self.terminate(Term::If { cond: held, then: own, else_: after_rest });
                    self.start(own);
                    self.emit(StmtKind::Assign(Place::Local(out), RValue::Use(Operand::Const(Const::Bool(true)))));
                    self.terminate(Term::Goto(join));
                    self.start(after_rest);
                }
                if inherited && self.a.classes.get(&class).is_some_and(|ci| ci.instance_proto.is_some()) {
                    let held = self.class_instance_proto_has(&object, &class, key.clone())?;
                    let (found, after_proto) = (self.fresh(), self.fresh());
                    self.terminate(Term::If { cond: held, then: found, else_: after_proto });
                    self.start(found);
                    self.emit(StmtKind::Assign(Place::Local(out), RValue::Use(Operand::Const(Const::Bool(true)))));
                    self.terminate(Term::Goto(join));
                    self.start(after_proto);
                }
                let has_own_defines = self.a.getter_own_defines.keys().any(|(c, _)| {
                    c == &class
                        || crate::infer::Infer::derives_from(self.a, &class, c)
                        || crate::infer::Infer::derives_from(self.a, c, &class)
                }) || crate::infer::Infer::derives_from(self.a, &class, "Error");
                if has_own_defines {
                    let got = self.rt_call("ts_error_get_prop", vec![object.clone(), key.clone()], Ty::Unknown, Repr::F64);
                    let got = self.into_temp(got, Ty::Unknown, Repr::F64);
                    let defined = self.into_temp(
                        RValue::Binary(BinOp::Ne, got, Operand::Const(Const::Undef)),
                        Ty::Bool,
                        Repr::Int,
                    );
                    let own = self.fresh();
                    self.terminate(Term::If { cond: defined, then: own, else_: fallback });
                    self.start(own);
                    self.emit(StmtKind::Assign(Place::Local(out), RValue::Use(Operand::Const(Const::Bool(true)))));
                    self.terminate(Term::Goto(join));
                } else {
                    self.terminate(Term::Goto(fallback));
                }
                self.start(fallback);
                Operand::Const(Const::Bool(true))
            }
            // `in` on a string is node's `TypeError`, a primitive having no
            // properties to search, which nothing here has the words of, so
            // it stops by name.
            Ty::Str | Ty::StrLit(_) | Ty::StrSet(_) if inherited => {
                let refuse = self.rt_call("ts_unknown_opaque", vec![], Ty::Void, Repr::Int);
                self.emit(StmtKind::Eval(refuse));
                self.terminate(Term::Goto(fallback));
                self.start(fallback);
                Operand::Const(Const::Bool(false))
            }
            // What is indexed has its indices and its length, and nothing
            // else of its own.
            other if crate::ty::has_own_length(other) => {
                let length = self.own_length(object.clone(), other).expect("a type with a length of its own");
                let length = self.into_temp(length, Ty::Num, Repr::Int);
                let index = self.rt_call("ts_index_key", vec![key.clone()], Ty::Num, Repr::Int);
                let index = self.into_temp(index, Ty::Num, Repr::Int);
                let low = self.into_temp(RValue::Binary(BinOp::Ge, index.clone(), Operand::Const(Const::Int(0))), Ty::Bool, Repr::Int);
                let high = self.into_temp(RValue::Binary(BinOp::Lt, index, length), Ty::Bool, Repr::Int);
                let inside = self.into_temp(RValue::Binary(BinOp::BitAnd, low, high), Ty::Bool, Repr::Int);
                let name = Operand::Const(Const::Str(self.intern("length")));
                let rv = self.rt_call("ts_str_eq", vec![key.clone(), name], Ty::Bool, Repr::Int);
                let named = self.into_temp(rv, Ty::Bool, Repr::Int);
                let cond = self.into_temp(RValue::Binary(BinOp::BitOr, inside, named), Ty::Bool, Repr::Int);
                let found = self.fresh();
                self.terminate(Term::If { cond, then: found, else_: fallback });
                self.start(found);
                self.emit(StmtKind::Assign(Place::Local(out), RValue::Use(Operand::Const(Const::Bool(true)))));
                self.terminate(Term::Goto(join));
                self.start(fallback);
                Operand::Const(Const::Bool(true))
            }
            // Node's `TypeError`, in node's words.
            Ty::Null | Ty::Undef | Ty::Void => {
                let throws = self.rt_call("ts_keys_of_nothing", vec![], Ty::Array(Arc::new(Ty::Str)), Repr::F64);
                self.emit(StmtKind::Eval(throws));
                self.terminate(Term::Goto(fallback));
                self.start(fallback);
                Operand::Const(Const::Bool(false))
            }
            // What the runtime lays out keeps what it holds behind its
            // methods and has no property of its own, and a number or a
            // boolean has none either. `in` on a primitive is node's
            // `TypeError`, which nothing here has the words of, so that one
            // stops by name.
            other if crate::ty::builtin(other).is_some()
                || matches!(other, Ty::Map(..) | Ty::Set(_) | Ty::Promise(_) | Ty::Awaitable(_) | Ty::Date | Ty::Iter(_) | Ty::Gen(..) | Ty::AsyncGen(_) | Ty::PortEvent(_) | Ty::Num | Ty::Bool | Ty::BigInt | Ty::Error | Ty::Never | Ty::Any) =>
            {
                if inherited && matches!(other, Ty::Num | Ty::Bool | Ty::BigInt) {
                    let refuse = self.rt_call("ts_unknown_opaque", vec![], Ty::Void, Repr::Int);
                    self.emit(StmtKind::Eval(refuse));
                }
                self.terminate(Term::Goto(fallback));
                self.start(fallback);
                Operand::Const(Const::Bool(true))
            }
            other => return err(self.file, self.span, format!(
                "whether a `{}` has a property under a name known as the program runs is not built", self.a.show(other))),
        };
        if inherited {
            let check_proto = match prototype {
                Operand::Const(Const::Bool(false)) => false,
                Operand::Const(Const::Bool(true)) => true,
                cond => {
                    let (check_bb, no_proto_bb) = (self.fresh(), self.fresh());
                    self.terminate(Term::If { cond, then: check_bb, else_: no_proto_bb });
                    self.start(no_proto_bb);
                    self.emit(StmtKind::Assign(Place::Local(out), RValue::Use(Operand::Const(Const::Bool(false)))));
                    self.terminate(Term::Goto(join));
                    self.start(check_bb);
                    true
                }
            };
            if check_proto {
                let function = matches!(ty.inner(), Ty::Fn(_));
                let extras: &[&str] = if function { &["name", "length", "caller", "arguments"] } else { &[] };
                // What the type's own prototypes declare is inherited as well:
                // `"map" in list` and `"get" in headers`.
                let surfaces = if function { Vec::new() } else { crate::api::surfaces_for(ty.inner()) };
                let untabled: &[&str] = if surfaces.contains(&"Array.prototype") { crate::api::array::UNTABLED } else { &[] };
                let mut seen: HashSet<&str> = HashSet::default();
                let entries: Vec<(String, ())> = std::iter::once("constructor")
                    .chain(extras.iter().copied())
                    .chain(untabled.iter().copied())
                    .chain(
                        crate::api::all()
                            .filter(|m| {
                                m.surface == "Object.prototype"
                                    || (function && m.surface == "Function.prototype")
                                    || surfaces.contains(&m.surface)
                            })
                            .map(|m| m.name),
                    )
                    .filter(|name| seen.insert(name))
                    .map(|name| (name.to_string(), ()))
                    .collect();
                self.switch_str_key(&key, entries, |b, ()| {
                    b.emit(StmtKind::Assign(Place::Local(out), RValue::Use(Operand::Const(Const::Bool(true)))));
                    b.terminate(Term::Goto(join));
                    Ok(())
                })?;
            }
        }
        self.emit(StmtKind::Assign(Place::Local(out), RValue::Use(Operand::Const(Const::Bool(false)))));
        self.terminate(Term::Goto(join));
        self.start(join);
        Ok(RValue::Use(Operand::Copy(Place::Local(out))))
    }

    /// The same question of a described box, which answers as the type it
    /// holds does. One of a kind nothing here asks stops the program by
    /// name if a run ever holds it, rather than the build for an arm no run
    /// may take.
    fn described_has_property(&mut self, subject: &Operand, _of: &Ty, key: Operand, inherited: bool) -> R<RValue> {
        let name = self.described_reader(Some(inherited))?;
        let call = self.user_call(name, vec![subject.clone(), key], Ty::Num, Repr::Int);
        let found = self.into_temp(call, Ty::Num, Repr::Int);
        Ok(RValue::Binary(BinOp::Ne, found, Operand::Const(Const::Int(0))))
    }

    /// A property of a described box under a name known as the program runs,
    /// as `unknown`: the type the box holds answers it as it would held
    /// alone, through the same entry a view's table calls.
    pub(in crate::build) fn described_property_get(&mut self, subject: &Operand, _of: &Ty, key: Operand) -> R<Operand> {
        let name = self.described_reader(None)?;
        let call = self.user_call(name, vec![subject.clone(), key], Ty::Unknown, Repr::F64);
        Ok(self.into_temp(call, Ty::Unknown, Repr::F64))
    }

    /// The function that reads a property by name off a described box, or
    /// asks whether it has one, once for the program: the box's id picks the
    /// type it holds, and that type's own reader answers. Written at each read
    /// it was every boxed layout's field names compared in turn, 1,625 string
    /// comparisons in one of upm's functions.
    fn described_reader(&mut self, presence: Option<bool>) -> R<String> {
        if let Some(name) = self.described_readers.get(&presence) { return Ok(name.clone()); }
        let name = format!("ts.described.{}.{}", if presence.is_some() { "has" } else { "get" }, self.described_readers.len());
        self.described_readers.insert(presence, name.clone());
        let flag = presence.unwrap_or(false);
        if self.defer_witnesses {
            self.defer_helper(crate::build::DeferredHelper::DescribedReader {
                name: name.clone(),
                presence: flag,
            });
            return Ok(name);
        }
        match self.build_described_reader_body(&name, flag) {
            Ok(body) => {
                self.extra.push(body);
                Ok(name)
            }
            Err(e) => {
                self.described_readers.remove(&presence);
                Err(e)
            }
        }
    }

    pub(in crate::build) fn build_described_reader_body(&mut self, name: &str, presence: bool) -> R<Body> {
        let presence = if name.starts_with("ts.described.has.") { Some(presence) } else { None };
        let saved = self.swap_out();
        let (answer, repr) = if presence.is_some() { (Ty::Num, Repr::Int) } else { (Ty::Unknown, Repr::F64) };
        self.body = Body::new(name.to_string(), (answer.clone(), repr));
        self.body.small = true;
        let subject = self.body.new_local(Ty::Unknown, Repr::F64, None);
        let key = self.body.new_local(Ty::Str, Repr::F64, None);
        self.body.params.extend([subject, key]);
        let entry = self.fresh();
        self.start_entry(entry);
        let (subject, key) = (Operand::Copy(Place::Local(subject)), Operand::Copy(Place::Local(key)));
        let out = self.temp(answer, repr);
        let absent = if presence.is_some() { Const::Int(0) } else { Const::Undef };
        self.emit(StmtKind::Assign(Place::Local(out), RValue::Use(Operand::Const(absent))));
        let join = self.fresh();
        let default = self.fresh();
        let is_plain_fn = |ty: &Ty| -> bool {
            !ty.is_opt()
                && matches!(
                    ty.inner(),
                    Ty::Fn(sig)
                        if !sig.construct
                            && !sig.callable_constructor
                            && !sig.abstract_construct
                            && sig.properties.is_none()
                            && crate::infer::class_constructed(sig).is_none()
                )
        };
        let id = self.into_temp(RValue::DescId(subject.clone()), Ty::Num, Repr::Int);
        let matched: Vec<(i64, Ty)> = self
            .all_described_ids()
            .filter(|(_, ty)| self.desc_allowed(ty))
            .map(|(i, ty)| (i, ty.clone()))
            .collect();
        let mut arms: Vec<(Const, BlockId)> = Vec::new();
        let mut plan: Vec<(BlockId, Ty)> = Vec::new();
        let mut fn_block: Option<BlockId> = None;
        for (id_val, ty) in matched {
            if is_plain_fn(&ty) {
                let b = *fn_block.get_or_insert_with(|| self.fresh());
                arms.push((Const::Int(id_val), b));
            } else {
                let b = self.fresh();
                arms.push((Const::Int(id_val), b));
                plan.push((b, ty));
            }
        }
        self.terminate(Term::Switch { scrutinee: id, arms, default });
        let built = (|| -> R<()> {
            if let Some(b) = fn_block {
                self.start(b);
                let any_fn = Ty::Fn(Arc::new(crate::ty::FnTy::any_fn()));
                let raw = RValue::SumGet {
                    value: subject.clone(),
                    ty: any_fn.clone(),
                    slot: crate::ty::SumSlot::Desc,
                };
                let object = self.into_temp(raw, any_fn.clone(), Repr::F64);
                let reader = self.property_adapter(&any_fn, presence)?;
                let call = RValue::Call {
                    func: Callee::Static(reader),
                    args: vec![object, key.clone(), Operand::Const(Const::Int(1))],
                };
                self.emit(StmtKind::Assign(Place::Local(out), call));
                self.terminate(Term::Goto(join));
            }
            for (b, holder) in plan {
                self.start(b);
                let raw = RValue::SumGet {
                    value: subject.clone(),
                    ty: holder.clone(),
                    slot: crate::ty::SumSlot::Desc,
                };
                let object = self.into_temp(raw, holder.clone(), Repr::F64);
                if !self.a.answers_presence(&holder) {
                    let refuse = self.rt_call("ts_unknown_opaque", vec![], Ty::Void, Repr::Int);
                    self.emit(StmtKind::Eval(refuse));
                } else {
                    let reader = self.property_adapter(&holder, presence)?;
                    let call = RValue::Call {
                        func: Callee::Static(reader),
                        args: vec![object, key.clone(), Operand::Const(Const::Int(1))],
                    };
                    self.emit(StmtKind::Assign(Place::Local(out), call));
                }
                self.terminate(Term::Goto(join));
            }
            self.start(default);
            Ok(())
        })();
        if built.is_ok() {
            self.terminate(Term::Goto(join));
            self.start(join);
            self.terminate(Term::Return(Some(Operand::Copy(Place::Local(out)))));
        }
        let body = std::mem::replace(&mut self.body, Body::new(String::new(), (Ty::Void, Repr::Int)));
        self.swap_in(saved);
        built?;
        Ok(body)
    }

    fn union_has_property(&mut self, object: Operand, ty: &Ty, key: Operand, inherited: bool) -> R<RValue> {
        let (selector, members): (_, Vec<(i64, Ty)>) = match ty.inner() {
            Ty::Union(id) => {
                let members = self.a.union_arms(*id).iter().map(|(_, layout, member)| {
                    let ty = match member {
                        FieldOwner::Shape(id) => Ty::Shape(*id),
                        FieldOwner::Class(name) => Ty::Class(name.clone()),
                        _ => unreachable!("union member is an object layout"),
                    };
                    (i64::from(self.a.layout_id(layout).expect("union member layout")), ty)
                }).collect();
                (RValue::UnionIndex(object.clone()), members)
            }
            Ty::Sum(_) | Ty::Unknown => {
                let members = self.a.tagged_slots(ty.inner()).expect("tagged union slots").into_iter()
                    .map(|(member, _, tag)| (i64::from(tag), member)).collect();
                (RValue::SumTag(object.clone()), members)
            }
            _ => unreachable!("union property query"),
        };
        let selector = self.into_temp(selector, Ty::Num, Repr::Int);
        let out = self.temp(Ty::Bool, Repr::Int);
        let join = self.fresh();
        for (tag, member) in members {
            let cond = self.into_temp(RValue::Binary(BinOp::Eq, selector.clone(), Operand::Const(Const::Int(tag))), Ty::Bool, Repr::Int);
            let found = self.fresh();
            let next = self.fresh();
            self.terminate(Term::If { cond, then: found, else_: next });
            self.start(found);
            let rv = if member == Ty::Described {
                self.described_has_property(&object, ty.inner(), key.clone(), inherited)?
            } else {
                let receiver = if matches!(ty.inner(), Ty::Sum(_) | Ty::Unknown) {
                    self.tagged_member_read(ty.inner(), &member, object.clone(), Repr::F64)
                } else {
                    self.into_temp(RValue::Use(object.clone()), member.clone(), Repr::F64)
                };
                self.object_has_property(receiver, &member, key.clone(), inherited)?
            };
            self.emit(StmtKind::Assign(Place::Local(out), rv));
            self.terminate(Term::Goto(join));
            self.start(next);
        }
        self.terminate(Term::Unreachable);
        self.start(join);
        Ok(RValue::Use(Operand::Copy(Place::Local(out))))
    }

    fn enum_indexed(&mut self, prop: &str, o: Operand, at: &Ty, ty: Ty, span: Span) -> R<RValue> {
        let Ty::Array(elem) = ty.inner() else {
            return err(self.file, span, format!("`Object.{prop}` should produce an array"));
        };
        let elem = (**elem).clone();
        let er = self.elem_r(&elem);
        let pair = match (prop, elem.inner()) {
            ("entries", Ty::Tuple(parts)) => {
                let Some(&tshape) = self.a.tuple_shape.get(parts.as_slice()) else {
                    return err(self.file, span, "this tuple type has no layout");
                };
                Some((tshape, parts.get(1).cloned().unwrap_or(Ty::Unknown)))
            }
            ("entries", _) => return err(self.file, span, "`Object.entries` should produce pairs"),
            _ => None,
        };
        let want = pair.as_ref().map_or(&elem, |(_, v)| v).clone();
        let want_repr = if pair.is_some() { Repr::F64 } else { er };
        let arr = self.into_temp(
            RValue::Array { elem: elem.clone(), elem_repr: er, items: vec![], on_stack: false },
            ty.clone(),
            Repr::F64,
        );
        match at.inner().clone() {
            Ty::Str | Ty::StrLit(_) | Ty::StrSet(_) => {
                let chars_ty = Ty::Array(Arc::new(Ty::Str));
                let chars = self.rt_call("ts_str_chars", vec![o], chars_ty.clone(), Repr::F64);
                let chars = self.into_temp(chars, chars_ty, Repr::F64);
                let base = chars.local().expect("a temporary is a local");
                self.each_index(&chars, |b, index| {
                    let ch = RValue::Load(Place::Index { base, index: Box::new(index.clone()) });
                    let (rv, t, r) = b.convert(ch, Ty::Str, Repr::F64, &want, want_repr);
                    let held = b.materialise(rv, t, r);
                    let item = match &pair {
                        Some((tshape, _)) => {
                            let key = b.rt_call("ts_int_to_str", vec![index], Ty::Str, Repr::F64);
                            let key = b.into_temp(key, Ty::Str, Repr::F64);
                            b.into_temp(RValue::tuple(*tshape, vec![key, held]), elem.clone(), Repr::F64)
                        }
                        None => held,
                    };
                    b.push_array(&arr, item, &elem, er);
                    Ok(())
                })?;
            }
            Ty::Array(src_el) => {
                let src_el = (*src_el).clone();
                let src_er = self.elem_r(&src_el);
                let base = o.local().expect("array in local");
                self.each_index(&o, |b, index| {
                    let load = RValue::Load(Place::Index { base, index: Box::new(index.clone()) });
                    let (rv, t, r) = b.convert(load, src_el.clone(), src_er, &want, want_repr);
                    let held = b.materialise(rv, t, r);
                    let item = match &pair {
                        Some((tshape, _)) => {
                            let key = b.rt_call("ts_int_to_str", vec![index], Ty::Str, Repr::F64);
                            let key = b.into_temp(key, Ty::Str, Repr::F64);
                            b.into_temp(RValue::tuple(*tshape, vec![key, held]), elem.clone(), Repr::F64)
                        }
                        None => held,
                    };
                    b.push_array(&arr, item, &elem, er);
                    Ok(())
                })?;
            }
            Ty::TypedArray(p) => {
                let src_el = p.elem_ty();
                let src_er = if p.is_float() { Repr::F64 } else { Repr::Int };
                let base = o.local().expect("typed array in local");
                self.each_index(&o, |b, index| {
                    let load = RValue::Load(Place::Index { base, index: Box::new(index.clone()) });
                    let (rv, t, r) = b.convert(load, src_el.clone(), src_er, &want, want_repr);
                    let held = b.materialise(rv, t, r);
                    let item = match &pair {
                        Some((tshape, _)) => {
                            let key = b.rt_call("ts_int_to_str", vec![index], Ty::Str, Repr::F64);
                            let key = b.into_temp(key, Ty::Str, Repr::F64);
                            b.into_temp(RValue::tuple(*tshape, vec![key, held]), elem.clone(), Repr::F64)
                        }
                        None => held,
                    };
                    b.push_array(&arr, item, &elem, er);
                    Ok(())
                })?;
            }
            other => {
                return err(self.file, span, format!("`Object.{prop}` over {other} is not supported yet in the MIR builder"));
            }
        }
        Ok(RValue::Use(arr))
    }

    fn enum_class(&mut self, prop: &str, o: &Operand, class: &str, ty: Ty, span: Span) -> R<RValue> {
        let Ty::Array(elem) = ty.inner() else {
            return err(self.file, span, format!("`Object.{prop}` should produce an array"));
        };
        let elem = (**elem).clone();
        let er = self.elem_r(&elem);
        let pair = match (prop, elem.inner()) {
            ("entries", Ty::Tuple(parts)) => {
                let Some(&tshape) = self.a.tuple_shape.get(parts.as_slice()) else {
                    return err(self.file, span, "this tuple type has no layout");
                };
                Some((tshape, parts.get(1).cloned().unwrap_or(Ty::Unknown)))
            }
            ("entries", _) => return err(self.file, span, "`Object.entries` should produce pairs"),
            _ => None,
        };
        let want = pair.as_ref().map_or(&elem, |(_, v)| v).clone();
        let want_repr = if pair.is_some() { Repr::F64 } else { er };
        let Some(base) = o.local() else {
            return err(self.file, span, format!("`Object.{prop}` needs a class local"));
        };
        let arr = self.into_temp(
            RValue::Array { elem: elem.clone(), elem_repr: er, items: vec![], on_stack: false },
            ty.clone(),
            Repr::F64,
        );
        self.each_class_layout(o, class, false, |b, held| {
            let owner = FieldOwner::Class(held.to_string());
            let all_fields = b.a.classes[held].fields.clone();
            let order: Vec<usize> = b
                .a
                .enumerable_fields(&Ty::Class(held.to_string()))
                .unwrap_or_default()
                .iter()
                .filter(|f| !f.name.starts_with("@@"))
                .filter_map(|f| all_fields.iter().position(|af| af.name == f.name))
                .collect();
            for idx in order {
                let field = &all_fields[idx];
                let present = b.is_present(base, &owner, idx as u32);
                let after = if let Some(cond) = present {
                    let (push_b, skip_b) = (b.fresh(), b.fresh());
                    b.terminate(Term::If { cond, then: push_b, else_: skip_b });
                    b.start(push_b);
                    Some(skip_b)
                } else {
                    None
                };
                let load = RValue::Load(Place::Field {
                    base,
                    index: idx as u32,
                    owner: owner.clone(),
                });
                let (rv, t, r) = b.convert(load, field.ty.clone(), field.repr, &want, want_repr);
                let val = b.materialise(rv, t, r);
                let item = match &pair {
                    Some((tshape, _)) => {
                        let key = Operand::Const(Const::Str(b.intern(&field.name)));
                        b.into_temp(RValue::tuple(*tshape, vec![key, val]), elem.clone(), Repr::F64)
                    }
                    None => val,
                };
                b.push_array(&arr, item, &elem, er);
                if let Some(skip_b) = after {
                    b.terminate(Term::Goto(skip_b));
                    b.start(skip_b);
                }
            }
            Ok(())
        })?;
        if crate::infer::class_rest_slot(self.a, class).is_some() {
            let rest = self.class_rest_of(o, class)?;
            let has = self.into_temp(
                RValue::Binary(BinOp::Ne, rest.clone(), Operand::Const(Const::Undef)),
                Ty::Bool,
                Repr::Int,
            );
            let (walk, done) = (self.fresh(), self.fresh());
            self.terminate(Term::If { cond: has, then: walk, else_: done });
            self.start(walk);
            let record_ty = crate::infer::rest_ty().inner().clone();
            let (rv, _, _) = self.convert(RValue::Use(rest), crate::infer::rest_ty(), Repr::F64, &record_ty, Repr::F64);
            let dict = self.into_temp(rv, record_ty, Repr::F64);
            let listed = Ty::Array(Arc::new(Ty::Str));
            let keys = self.rt_call("ts_record_keys", vec![dict.clone()], listed.clone(), Repr::F64);
            let keys = self.into_temp(keys, listed, Repr::F64);
            let kbase = keys.local().expect("keys local");
            self.each_index(&keys, |b, index| {
                let key = b.into_temp(RValue::Load(Place::Index { base: kbase, index: Box::new(index) }), Ty::Str, Repr::F64);
                let raw = b.dict_get(dict.clone(), key.clone(), &Ty::Unknown, Ty::Unknown, Repr::F64);
                let (rv, t, r) = b.convert(raw, Ty::Unknown, Repr::F64, &want, want_repr);
                let val = b.materialise(rv, t, r);
                let item = match &pair {
                    Some((tshape, _)) => {
                        b.into_temp(RValue::tuple(*tshape, vec![key, val]), elem.clone(), Repr::F64)
                    }
                    None => val,
                };
                b.push_array(&arr, item, &elem, er);
                Ok(())
            })?;
            self.terminate(Term::Goto(done));
            self.start(done);
        }
        Ok(RValue::Use(arr))
    }

    fn enum_unknown_or_union(&mut self, prop: &str, o: Operand, at: &Ty, ty: Ty, span: Span) -> R<RValue> {
        let Ty::Array(elem) = ty.inner() else {
            return err(self.file, span, format!("`Object.{prop}` should produce an array"));
        };
        let elem = (**elem).clone();
        let er = self.elem_r(&elem);
        let pair_val = match (prop, elem.inner()) {
            ("entries", Ty::Tuple(parts)) => Some(parts.get(1).cloned().unwrap_or(Ty::Unknown)),
            ("entries", _) => return err(self.file, span, "`Object.entries` should produce pairs"),
            _ => None,
        };
        let whole = o.clone();
        let of = at.inner().clone();
        let (rv, _, _) = self.dispatch_members(o, at.inner(), ty.clone(), Repr::F64, span, |b, member, mt| {
            let empty_arr = || -> R<(RValue, Ty, Repr)> {
                Ok((
                    RValue::Array { elem: elem.clone(), elem_repr: er, items: vec![], on_stack: false },
                    ty.clone(),
                    Repr::F64,
                ))
            };
            match mt.inner().clone() {
                Ty::Described => {
                    let (rv, t, r) = b.convert(RValue::Use(whole.clone()), of.clone(), Repr::F64, &Ty::Unknown, Repr::F64);
                    let cell = b.materialise(rv, t, r);
                    let fields = b.boxed_fields(&cell);
                    let given = b.into_temp(
                        RValue::Binary(BinOp::Ne, fields.clone(), Operand::Const(Const::Undef)),
                        Ty::Bool,
                        Repr::Int,
                    );
                    let out = b.temp(ty.clone(), Repr::F64);
                    let (hit, empty, done) = (b.fresh(), b.fresh(), b.fresh());
                    b.terminate(Term::If { cond: given, then: hit, else_: empty });
                    b.start(hit);
                    let hit_rv = if prop == "values" {
                        let helper = b.record_values(&fields, &elem);
                        b.rt_call(helper, vec![fields], ty.clone(), Repr::F64)
                    } else {
                        let vty = pair_val.clone().unwrap_or(Ty::Unknown);
                        let helper = b.record_values(&fields, &vty);
                        b.zip_entries(fields, "ts_record_keys", helper, &Ty::Str, &vty, span)?
                    };
                    b.emit(StmtKind::Assign(Place::Local(out), hit_rv));
                    b.terminate(Term::Goto(done));
                    b.start(empty);
                    let (emp_rv, _, _) = empty_arr()?;
                    b.emit(StmtKind::Assign(Place::Local(out), emp_rv));
                    b.terminate(Term::Goto(done));
                    b.start(done);
                    Ok((RValue::Use(Operand::Copy(Place::Local(out))), ty.clone(), Repr::F64))
                }
                Ty::Dict(_) => {
                    let rv = if prop == "values" {
                        let helper = b.record_values(&member, &elem);
                        b.rt_call(helper, vec![member], ty.clone(), Repr::F64)
                    } else {
                        let vty = pair_val.clone().unwrap_or(Ty::Unknown);
                        let helper = b.record_values(&member, &vty);
                        b.zip_entries(member, "ts_record_keys", helper, &Ty::Str, &vty, span)?
                    };
                    Ok((rv, ty.clone(), Repr::F64))
                }
                Ty::Array(_) | Ty::Str | Ty::StrLit(_) | Ty::StrSet(_) | Ty::TypedArray(_) => {
                    let rv = b.enum_indexed(prop, member, &mt, ty.clone(), span)?;
                    Ok((rv, ty.clone(), Repr::F64))
                }
                Ty::Shape(idx) => b.shape_enumeration(prop, &member, idx, ty.clone(), span),
                Ty::Class(cls) => {
                    let rv = b.enum_class(prop, &member, &cls, ty.clone(), span)?;
                    Ok((rv, ty.clone(), Repr::F64))
                }
                Ty::Iface(view) => {
                    let rv = b.view_enumeration(prop, member, view, ty.clone(), span)?;
                    Ok((rv, ty.clone(), Repr::F64))
                }
                Ty::Fn(_) => {
                    let rv = if prop == "values" {
                        b.rt_call("ts_function_property_values", vec![member], ty.clone(), Repr::F64)
                    } else {
                        let vty = pair_val.clone().unwrap_or(Ty::Any);
                        b.zip_entries(member, "ts_function_property_keys", "ts_function_property_values", &Ty::Str, &vty, span)?
                    };
                    Ok((rv, ty.clone(), Repr::F64))
                }
                Ty::Null | Ty::Undef | Ty::Void => {
                    let throws = b.rt_call("ts_keys_of_nothing", vec![], Ty::Array(Arc::new(Ty::Str)), Repr::F64);
                    b.emit(StmtKind::Eval(throws));
                    empty_arr()
                }
                _ => empty_arr(),
            }
        })?;
        Ok(rv)
    }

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
        let o = self.snapshot(o, &at, ar, self.rest_impure(std::iter::once(Some(ke))));
        let dk = self.dict_key_of(ke)?;
        if !matches!(
            at.inner(),
            Ty::Unknown | Ty::Sum(_) | Ty::Num | Ty::Bool | Ty::BigInt | Ty::Null | Ty::Undef | Ty::Void
        ) {
            self.require_property_receiver(o.clone());
        }
        if matches!(at.inner(), Ty::Dict(_)) {
            let rv = self.dict_has_key(o, dk, c.span)?;
            let _ = (ty, repr);
            return Ok((rv, Ty::Bool, Repr::Int));
        }
        let (rv, _, _) = self.dispatch_dict_key(
            dk,
            Ty::Bool,
            Repr::Int,
            c.span,
            |b, key| {
                let rv = b.object_has_property(o.clone(), &at, key, false)?;
                Ok((rv, Ty::Bool, Repr::Int))
            },
            |b, sym| {
                if matches!(at.inner(), Ty::Class(_) | Ty::Union(_)) {
                    let skey = symbol_to_prop_key(b, sym);
                    let got = b.rt_call("ts_error_get_prop", vec![o.clone(), skey], Ty::Unknown, Repr::F64);
                    let got = b.into_temp(got, Ty::Unknown, Repr::F64);
                    let has = RValue::Binary(BinOp::Ne, got, Operand::Const(Const::Undef));
                    return Ok((has, Ty::Bool, Repr::Int));
                }
                if matches!(at.inner(), Ty::Unknown | Ty::Any | Ty::Sum(_)) {
                    let (urv, ut, ur) = b.convert(RValue::Use(o.clone()), at.clone(), ar, &Ty::Unknown, Repr::F64);
                    let boxed = b.materialise(urv, ut, ur);
                    let dict_ty = Ty::Dict(Arc::new(Ty::Unknown));
                    if let Some((_, rec_tag)) = b.a.slot_of(&Ty::Unknown, &dict_ty) {
                        let out = b.temp(Ty::Bool, Repr::Int);
                        let tag = b.into_temp(RValue::SumTag(boxed.clone()), Ty::Num, Repr::Int);
                        let is_rec = b.into_temp(
                            RValue::Binary(BinOp::Eq, tag, Operand::Const(Const::Int(i64::from(rec_tag)))),
                            Ty::Bool,
                            Repr::Int,
                        );
                        let (hit, miss, join) = (b.fresh(), b.fresh(), b.fresh());
                        b.terminate(Term::If { cond: is_rec, then: hit, else_: miss });
                        b.start(hit);
                        let d = b.into_temp(b.sum_get(&Ty::Unknown, &dict_ty, boxed), dict_ty, Repr::F64);
                        let has = b.rt_call("ts_dict_has_sym", vec![d, sym], Ty::Bool, Repr::Int);
                        b.emit(StmtKind::Assign(Place::Local(out), has));
                        b.terminate(Term::Goto(join));
                        b.start(miss);
                        b.emit(StmtKind::Assign(Place::Local(out), RValue::Use(Operand::Const(Const::Bool(false)))));
                        b.terminate(Term::Goto(join));
                        b.start(join);
                        return Ok((RValue::Use(Operand::Copy(Place::Local(out))), Ty::Bool, Repr::Int));
                    }
                }
                Ok((RValue::Use(Operand::Const(Const::Bool(false))), Ty::Bool, Repr::Int))
            },
        )?;
        let _ = (ty, repr);
        Ok((rv, Ty::Bool, Repr::Int))
    }

    /// The names a layout enumerates, in JavaScript's order.
    ///
    /// Where the layout records which properties were written, the answer is
    /// not a constant: `Object.keys({ y: 2 } as { x?: number; y: number })` is
    /// `["y"]`, and only the object knows. Everything else keeps the constant
    /// array, which is most objects.
    fn class_keys(&mut self, object: &Operand, class: &str, ty: Ty, span: Span) -> R<RValue> {
        let mut variants = Vec::new();
        for candidate in &self.a.class_order {
            if !self.a.instantiated.contains(candidate)
                || !crate::infer::Infer::derives_from(self.a, candidate, class)
            { continue; }
            let fields = self.a.classes[candidate].fields.clone();
            let order: Vec<_> = self.a.enumerable_fields(&Ty::Class(candidate.clone())).unwrap_or_default()
                .iter().filter(|field| !field.name.starts_with("@@"))
                .filter_map(|field| fields.iter().position(|f| f.name == field.name)).collect();
            variants.push((FieldOwner::Class(candidate.clone()), fields, order));
        }
        if variants.is_empty() {
            return Ok(self.rt_call("ts_index_keys", vec![Operand::Const(Const::Int(0))], ty, Repr::F64));
        }
        let names = |fields: &[crate::infer::Field], order: &[usize]| {
            order.iter().map(|&i| (fields[i].name.clone(), fields[i].may_be_absent())).collect::<Vec<_>>()
        };
        let first = names(&variants[0].1, &variants[0].2);
        let base_keys = if variants.len() == 1 || (!first.iter().any(|(_, optional)| *optional)
            && variants.iter().all(|(_, fields, order)| names(fields, order) == first))
        {
            let (owner, fields, order) = variants.remove(0);
            self.layout_keys(object, owner, &order, &fields, ty.clone(), span)?
        } else {
            let out = self.temp(ty.clone(), Repr::F64);
            let join = self.fresh();
            let default = self.fresh();
            let mut arms = Vec::new();
            let mut plan = Vec::new();
            for (owner, fields, order) in variants {
                let id = self.a.layout_id(&owner).expect("numbered class layout");
                let block = self.fresh();
                arms.push((Const::Int(i64::from(id)), block));
                plan.push((block, owner, fields, order));
            }
            let tag = self.into_temp(RValue::UnionIndex(object.clone()), Ty::Num, Repr::Int);
            self.terminate(Term::Switch { scrutinee: tag, arms, default });
            for (block, owner, fields, order) in plan {
                self.start(block);
                let keys = self.layout_keys(object, owner, &order, &fields, ty.clone(), span)?;
                self.emit(StmtKind::Assign(Place::Local(out), keys));
                self.terminate(Term::Goto(join));
            }
            self.start(default);
            self.terminate(Term::Unreachable);
            self.start(join);
            RValue::Use(Operand::Copy(Place::Local(out)))
        };
        if crate::infer::class_rest_slot(self.a, class).is_none() {
            return Ok(base_keys);
        }
        let arr = self.into_temp(base_keys, ty.clone(), Repr::F64);
        let rest = self.class_rest_of(object, class)?;
        let has = self.into_temp(
            RValue::Binary(BinOp::Ne, rest.clone(), Operand::Const(Const::Undef)),
            Ty::Bool,
            Repr::Int,
        );
        let (walk, done) = (self.fresh(), self.fresh());
        self.terminate(Term::If { cond: has, then: walk, else_: done });
        self.start(walk);
        let record_ty = crate::infer::rest_ty().inner().clone();
        let (rv, _, _) = self.convert(RValue::Use(rest), crate::infer::rest_ty(), Repr::F64, &record_ty, Repr::F64);
        let dict = self.into_temp(rv, record_ty, Repr::F64);
        let extra = self.rt_call("ts_record_keys", vec![dict], ty.clone(), Repr::F64);
        let extra = self.into_temp(extra, ty, Repr::F64);
        let ebase = extra.local().expect("extra keys local");
        self.each_index(&extra, |b, index| {
            let key = b.into_temp(RValue::Load(Place::Index { base: ebase, index: Box::new(index) }), Ty::Str, Repr::F64);
            b.push_array(&arr, key, &Ty::Str, Repr::F64);
            Ok(())
        })?;
        self.terminate(Term::Goto(done));
        self.start(done);
        Ok(RValue::Use(arr))
    }

    fn layout_keys(
        &mut self,
        o: &Operand,
        owner: FieldOwner,
        order: &[usize],
        fields: &[crate::infer::Field],
        ty: Ty,
        span: Span,
    ) -> R<RValue> {
        if order.iter().any(|&i| fields[i].may_be_absent()) && self.presence_of(&owner).is_some() {
            let Some(base) = o.local() else {
                return err(self.file, span, "this object is not supported yet in the MIR builder");
            };
            let arr = self.into_temp(
                RValue::Array { elem: Ty::Str, elem_repr: Repr::F64, items: vec![], on_stack: false },
                ty,
                Repr::F64,
            );
            for &i in order {
                let name = self.intern(&fields[i].name);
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
            let s = self.intern(&fields[i].name);
            items.push(Operand::Const(Const::Str(s)));
        }
        Ok(RValue::Array { elem: Ty::Str, elem_repr: Repr::F64, items, on_stack: false })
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
                let value = self.materialise(rv, at.clone(), ar);
                self.store_proto_slots(&class, &value, &at, Some(&names), span)?;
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
                let is_open_src = matches!(source_ty.inner(), Ty::Unknown)
                    || (matches!(source_ty.inner(), Ty::Sum(_))
                        && self.a.tagged_members(source_ty.inner()).is_some_and(|ms| crate::api::object::open_object(&ms)));
                if is_open_src && matches!(value_ty.inner(), Ty::Unknown) {
                    self.copy_source_into_unknown_record(&target, &source, &source_ty, Repr::F64, span)?;
                    continue;
                }
                let layout = match source_ty.inner() {
                    Ty::Dict(value) if **value == *value_ty => None,
                    Ty::Shape(si) => Some(*si),
                    _ => return err(self.file, span, "record assignment requires matching value representations"),
                };
                let join = if source_ty.is_opt() {
                    let absent = self.is_nullish(source.clone(), &source_ty);
                    let copy = self.fresh();
                    let join = self.fresh();
                    self.terminate(Term::If { cond: absent, then: join, else_: copy });
                    self.start(copy);
                    Some(join)
                } else { None };
                match layout {
                    None => {
                        let copy = self.rt_call("ts_map_extend", vec![target.clone(), source], Ty::Void, Repr::Int);
                        self.emit(StmtKind::Eval(copy));
                    }
                    Some(si) => self.layout_into_record(&target, &source, si, &value_ty, span)?,
                }
                if let Some(join) = join {
                    self.terminate(Term::Goto(join));
                    self.start(join);
                }
            }
            return Ok((RValue::Use(target), ty, Repr::F64));
        }
        let first_ty = self.node_ty(first.node_id());
        let open_target = matches!(first_ty.inner(), Ty::Unknown)
            || (matches!(first_ty.inner(), Ty::Sum(_))
                && self.a.tagged_members(first_ty.inner()).is_some_and(|ms| crate::api::object::open_object(&ms)));
        if open_target {
            let mut values = Vec::new();
            for (index, expression) in args.iter().enumerate() {
                let (rv, at, ar) = self.expr(expression)?;
                let value = self.materialise(rv, at.clone(), ar);
                let impure = self.rest_impure(args[index + 1..].iter().map(|e| Some(*e)));
                let value = self.snapshot(value, &at, ar, impure);
                values.push((value, at, ar));
            }
            let (target, tty, tr) = values[0].clone();
            let is_nullish = self.is_nullish(target.clone(), &tty);
            let (bad, ok) = (self.fresh(), self.fresh());
            self.terminate(Term::If { cond: is_nullish, then: bad, else_: ok });
            self.start(bad);
            let throws = self.rt_call("ts_keys_of_nothing", vec![], Ty::Array(Arc::new(Ty::Str)), Repr::F64);
            self.emit(StmtKind::Eval(throws));
            self.terminate(Term::Unreachable);
            self.start(ok);

            let dict_ty = Ty::Dict(Arc::new(Ty::Unknown));
            let of = tty.inner().clone();
            let done_bb = self.fresh();
            if let Some((_, dict_tag)) = self.a.slot_of(&of, &dict_ty) {
                let tag = self.into_temp(RValue::SumTag(target.clone()), Ty::Num, Repr::Int);
                let is_dict = self.into_temp(
                    RValue::Binary(BinOp::Eq, tag, Operand::Const(Const::Int(i64::from(dict_tag)))),
                    Ty::Bool,
                    Repr::Int,
                );
                let (dict_bb, next_bb) = (self.fresh(), self.fresh());
                self.terminate(Term::If { cond: is_dict, then: dict_bb, else_: next_bb });

                self.start(dict_bb);
                let target_dict = self.tagged_member_read(&of, &dict_ty, target.clone(), Repr::F64);
                for (src, sty, sr) in &values[1..] {
                    self.copy_source_into_unknown_record(&target_dict, src, sty, *sr, span)?;
                }
                self.terminate(Term::Goto(done_bb));
                self.start(next_bb);
            }
            let fn_members: Vec<Ty> = self
                .a
                .tagged_members(&of)
                .map(|ms| ms.into_iter().filter(|m| matches!(m, Ty::Fn(_))).collect())
                .unwrap_or_default();
            for fn_member in fn_members {
                let Some((_, fn_tag)) = self.a.slot_of(&of, &fn_member) else {
                    continue;
                };
                let tag = self.into_temp(RValue::SumTag(target.clone()), Ty::Num, Repr::Int);
                let is_fn = self.into_temp(
                    RValue::Binary(BinOp::Eq, tag, Operand::Const(Const::Int(i64::from(fn_tag)))),
                    Ty::Bool,
                    Repr::Int,
                );
                let (fn_bb, next_bb) = (self.fresh(), self.fresh());
                self.terminate(Term::If { cond: is_fn, then: fn_bb, else_: next_bb });
                self.start(fn_bb);
                let fn_obj = self.tagged_member_read(&of, &fn_member, target.clone(), Repr::F64);
                for (src, sty, sr) in &values[1..] {
                    if matches!(sty.inner(), Ty::Null | Ty::Undef | Ty::Void) {
                        continue;
                    }
                    let (srv, _, _) = self.convert(RValue::Use(src.clone()), sty.clone(), *sr, &Ty::Unknown, Repr::F64);
                    let src_unk = self.materialise(srv, Ty::Unknown, Repr::F64);
                    let nullish = self.is_nullish(src_unk.clone(), &Ty::Unknown);
                    let (copy_bb, skip_src) = (self.fresh(), self.fresh());
                    self.terminate(Term::If { cond: nullish, then: skip_src, else_: copy_bb });
                    self.start(copy_bb);
                    let keys = self.own_keys(&src_unk, &Ty::Unknown, span)?;
                    let kbase = keys.local().expect("keys local");
                    let getter = self.property_getter(&Ty::Unknown)?;
                    self.each_index(&keys, |b, index| {
                        let key = b.into_temp(
                            RValue::Load(Place::Index { base: kbase, index: Box::new(index) }),
                            Ty::Str,
                            Repr::F64,
                        );
                        let val_rv = b.user_call(
                            getter.clone(),
                            vec![src_unk.clone(), key.clone(), Operand::Const(Const::Int(1))],
                            Ty::Unknown,
                            Repr::F64,
                        );
                        let val = b.into_temp(val_rv, Ty::Unknown, Repr::F64);
                        let call = b.rt_call(
                            "ts_function_property_set",
                            vec![
                                fn_obj.clone(),
                                key,
                                val,
                                Operand::Const(Const::ElemOps(Ty::Unknown)),
                            ],
                            Ty::Void,
                            Repr::Int,
                        );
                        b.emit(StmtKind::Eval(call));
                        Ok(())
                    })?;
                    self.terminate(Term::Goto(skip_src));
                    self.start(skip_src);
                }
                self.terminate(Term::Goto(done_bb));
                self.start(next_bb);
            }
            if let Some((_, desc_tag)) = self.a.slot_of(&of, &Ty::Described) {
                let tag2 = self.into_temp(RValue::SumTag(target.clone()), Ty::Num, Repr::Int);
                let is_desc = self.into_temp(
                    RValue::Binary(BinOp::Eq, tag2, Operand::Const(Const::Int(i64::from(desc_tag)))),
                    Ty::Bool,
                    Repr::Int,
                );
                let (desc_bb, skip_bb) = (self.fresh(), self.fresh());
                self.terminate(Term::If { cond: is_desc, then: desc_bb, else_: skip_bb });
                self.start(desc_bb);
                let (trv, _, _) = self.convert(RValue::Use(target.clone()), tty.clone(), tr, &Ty::Unknown, Repr::F64);
                let target_unk = self.materialise(trv, Ty::Unknown, Repr::F64);
                let helper = self.assign_described_helper()?;
                for (src, sty, sr) in &values[1..] {
                    if matches!(sty.inner(), Ty::Null | Ty::Undef | Ty::Void) {
                        continue;
                    }
                    let (srv, _, _) = self.convert(RValue::Use(src.clone()), sty.clone(), *sr, &Ty::Unknown, Repr::F64);
                    let src_unk = self.materialise(srv, Ty::Unknown, Repr::F64);
                    let call = self.user_call(helper.clone(), vec![target_unk.clone(), src_unk], Ty::Void, Repr::Int);
                    self.emit(StmtKind::Eval(call));
                }
                self.terminate(Term::Goto(skip_bb));
                self.start(skip_bb);
            }
            self.terminate(Term::Goto(done_bb));
            self.start(done_bb);
            return Ok(self.convert(RValue::Use(target), tty, tr, &ty, Repr::F64));
        }
        if let Ty::Array(raw_elem) = first_ty.inner().clone() {
            let raw_elem = (*raw_elem).clone();
            let mut values = Vec::new();
            for (index, expression) in args.iter().enumerate() {
                let (rv, at, ar) = self.expr(expression)?;
                let value = self.materialise(rv, at.clone(), ar);
                let impure = self.rest_impure(args[index + 1..].iter().map(|e| Some(*e)));
                let value = self.snapshot(value, &at, ar, impure);
                values.push((value, at, ar));
            }
            let (target, tty, tr) = values[0].clone();
            self.require_property_receiver(target.clone());
            let Some(tbase) = target.local() else {
                return err(self.file, span, "an assignment target needs a local");
            };
            let never_elem = matches!(raw_elem.inner(), Ty::Never);
            if never_elem {
                let adopt = self.rt_call(
                    "ts_array_adopt",
                    vec![target.clone(), elem_ops_operand(&Ty::Unknown)],
                    Ty::Void,
                    Repr::Int,
                );
                self.emit(StmtKind::Eval(adopt));
            }
            let elem_repr = self.elem_r(&raw_elem);
            let store_at = |b: &mut Self, idx: Operand, val: Operand, vt: Ty, vr: Repr| {
                b.ensure_capacity(target.clone(), idx.clone());
                if never_elem {
                    let (urv, ut, ur) = b.convert(RValue::Use(val), vt, vr, &Ty::Unknown, Repr::F64);
                    let u = b.materialise(urv, ut, ur);
                    let call = b.rt_call(
                        "ts_array_store_unknown",
                        vec![target.clone(), idx, u],
                        Ty::Void,
                        Repr::Int,
                    );
                    b.emit(StmtKind::Eval(call));
                } else {
                    let (stored, _, _) = b.convert(RValue::Use(val), vt, vr, &raw_elem, elem_repr);
                    b.store_into(
                        &Place::Index { base: tbase, index: Box::new(idx) },
                        stored,
                        &raw_elem,
                        elem_repr,
                    );
                }
            };
            for (src, sty, sr) in values.into_iter().skip(1) {
                if matches!(sty.inner(), Ty::Null | Ty::Undef | Ty::Void) {
                    continue;
                }
                let join = if sty.is_opt() {
                    let absent = self.is_nullish(src.clone(), &sty);
                    let copy = self.fresh();
                    let join = self.fresh();
                    self.terminate(Term::If { cond: absent, then: join, else_: copy });
                    self.start(copy);
                    Some(join)
                } else {
                    None
                };
                let (src, inner_ty, inner_r) = if sty.is_opt() {
                    let (u, ur) = self.payload_of(src, &sty, sr);
                    (u, sty.inner().clone(), ur)
                } else {
                    (src, sty, sr)
                };
                match inner_ty.clone() {
                    Ty::Dict(sv) => {
                        let sv = (*sv).clone();
                        let opt_sv = sv.clone().opt();
                        let keys = self.rt_call(
                            "ts_record_keys",
                            vec![src.clone()],
                            Ty::Array(Arc::new(Ty::Str)),
                            Repr::F64,
                        );
                        let keys = self.into_temp(keys, Ty::Array(Arc::new(Ty::Str)), Repr::F64);
                        let kbase = keys.local().expect("keys local");
                        self.each_index(&keys, |b, ki| {
                            let key = b.into_temp(
                                RValue::Load(Place::Index { base: kbase, index: Box::new(ki) }),
                                Ty::Str,
                                Repr::F64,
                            );
                            let idx_rv = b.rt_call("ts_index_key", vec![key.clone()], Ty::Num, Repr::Int);
                            let idx = b.into_temp(idx_rv, Ty::Num, Repr::Int);
                            let valid = b.into_temp(
                                RValue::Binary(BinOp::Ge, idx.clone(), Operand::Const(Const::Int(0))),
                                Ty::Bool,
                                Repr::Int,
                            );
                            let (store_bb, skip_bb) = (b.fresh(), b.fresh());
                            b.terminate(Term::If { cond: valid, then: store_bb, else_: skip_bb });
                            b.start(store_bb);
                            let got = b.dict_get(src.clone(), key, &sv, opt_sv.clone(), Repr::F64);
                            let got_op = b.into_temp(got, opt_sv.clone(), Repr::F64);
                            let (val, vr) = if opt_sv.is_opt() {
                                b.payload_of(got_op, &opt_sv, Repr::F64)
                            } else {
                                (got_op, Repr::F64)
                            };
                            store_at(b, idx, val, sv.clone(), vr);
                            b.terminate(Term::Goto(skip_bb));
                            b.start(skip_bb);
                            Ok(())
                        })?;
                    }
                    Ty::Array(se) => {
                        let se = (*se).clone();
                        let ser = self.elem_r(&se);
                        if let Some(sbase) = src.local() {
                            self.each_index(&src, |b, idx| {
                                let val = b.into_temp(
                                    RValue::Load(Place::Index { base: sbase, index: Box::new(idx.clone()) }),
                                    se.clone(),
                                    ser,
                                );
                                store_at(b, idx, val, se.clone(), ser);
                                Ok(())
                            })?;
                        }
                    }
                    Ty::Shape(si) | Ty::Iface(si) => {
                        let fields = self.a.shapes[si as usize].fields.clone();
                        for f in fields {
                            let Ok(n) = f.name.parse::<u32>() else { continue };
                            if n.to_string() != f.name {
                                continue;
                            }
                            if let Some((frv, ft, fr)) = self.named_field_value(&src, &inner_ty, &f.name, span)? {
                                let fv = self.materialise(frv, ft.clone(), fr);
                                store_at(self, Operand::Const(Const::Int(i64::from(n))), fv, ft, fr);
                            }
                        }
                    }
                    Ty::Unknown | Ty::Any | Ty::Sum(_) => {
                        let (srv, _, _) = self.convert(RValue::Use(src), inner_ty, inner_r, &Ty::Unknown, Repr::F64);
                        let src_unk = self.materialise(srv, Ty::Unknown, Repr::F64);
                        let nullish = self.is_nullish(src_unk.clone(), &Ty::Unknown);
                        let (copy_bb, skip_src) = (self.fresh(), self.fresh());
                        self.terminate(Term::If { cond: nullish, then: skip_src, else_: copy_bb });
                        self.start(copy_bb);
                        let keys = self.own_keys(&src_unk, &Ty::Unknown, span)?;
                        let kbase = keys.local().expect("keys local");
                        let getter = self.property_getter(&Ty::Unknown)?;
                        self.each_index(&keys, |b, ki| {
                            let key = b.into_temp(
                                RValue::Load(Place::Index { base: kbase, index: Box::new(ki) }),
                                Ty::Str,
                                Repr::F64,
                            );
                            let idx_rv = b.rt_call("ts_index_key", vec![key.clone()], Ty::Num, Repr::Int);
                            let idx = b.into_temp(idx_rv, Ty::Num, Repr::Int);
                            let valid = b.into_temp(
                                RValue::Binary(BinOp::Ge, idx.clone(), Operand::Const(Const::Int(0))),
                                Ty::Bool,
                                Repr::Int,
                            );
                            let (store_bb, skip_bb) = (b.fresh(), b.fresh());
                            b.terminate(Term::If { cond: valid, then: store_bb, else_: skip_bb });
                            b.start(store_bb);
                            let val_rv = b.user_call(
                                getter.clone(),
                                vec![src_unk.clone(), key, Operand::Const(Const::Int(1))],
                                Ty::Unknown,
                                Repr::F64,
                            );
                            let val = b.into_temp(val_rv, Ty::Unknown, Repr::F64);
                            store_at(b, idx, val, Ty::Unknown, Repr::F64);
                            b.terminate(Term::Goto(skip_bb));
                            b.start(skip_bb);
                            Ok(())
                        })?;
                        self.terminate(Term::Goto(skip_src));
                        self.start(skip_src);
                    }
                    _ => {}
                }
                if let Some(join) = join {
                    self.terminate(Term::Goto(join));
                    self.start(join);
                }
            }
            return Ok(self.convert(RValue::Use(target), tty, tr, &ty, Repr::F64));
        }
        if matches!(first_ty.inner(), Ty::Shape(si) if self.a.shapes[*si as usize].fields.is_empty())
            && matches!(ty.inner(), Ty::Dict(v) if matches!(v.inner(), Ty::Unknown))
        {
            let (rv0, at0, ar0) = self.expr(first)?;
            let _ = self.materialise(rv0, at0, ar0);
            let target_dict = self.dict_new(&Ty::Unknown, ty.clone());
            let target_dict = self.into_temp(target_dict, ty.clone(), Repr::F64);
            let mut values = Vec::new();
            for (index, expression) in args[1..].iter().enumerate() {
                let (rv, at, ar) = self.expr(expression)?;
                let value = self.materialise(rv, at.clone(), ar);
                let impure = self.rest_impure(args[index + 2..].iter().map(|e| Some(*e)));
                let value = self.snapshot(value, &at, ar, impure);
                values.push((value, at, ar));
            }
            for (src, sty, sr) in &values {
                self.copy_source_into_unknown_record(&target_dict, src, sty, *sr, span)?;
            }
            return Ok((RValue::Use(target_dict), ty, Repr::F64));
        }
        if matches!(self.node_ty(first.node_id()).inner(), Ty::Fn(_)) {
            let (rv, target_ty, target_r) = self.expr(first)?;
            let target = self.materialise(rv, target_ty.clone(), target_r);
            let mut sources = Vec::new();
            for source in &args[1..] {
                let (rv, at, ar) = self.expr(source)?;
                let value = self.materialise(rv, at.clone(), ar);
                sources.push((value, at, ar));
            }
            for (source, at, ar) in sources {
                if matches!(at.inner(), Ty::Null | Ty::Undef | Ty::Void) {
                    continue;
                }
                if let Some(owner) = self.layout_owner(&at)
                    && !at.is_opt()
                {
                    let fields = self.layout_fields(&owner).unwrap_or_default();
                    let Some(base) = source.local() else {
                        return err(self.file, span, "an assignment source needs a local");
                    };
                    let order: Vec<usize> = match &owner {
                        FieldOwner::Shape(shape) if !self.a.shapes[*shape as usize].keys.is_empty() => self.a.shapes[*shape as usize]
                            .keys
                            .iter()
                            .filter_map(|name| fields.iter().position(|field| &field.name == name))
                            .collect(),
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
                        } else {
                            None
                        };
                        let value = RValue::Load(Place::Field { base, index: index as u32, owner: owner.clone() });
                        self.function_property_set(target.clone(), &field.name, value, field.ty.clone(), field.repr);
                        if let Some(join) = join {
                            self.terminate(Term::Goto(join));
                            self.start(join);
                        }
                    }
                    continue;
                }
                let (srv, _, _) = self.convert(RValue::Use(source), at, ar, &Ty::Unknown, Repr::F64);
                let src_unk = self.materialise(srv, Ty::Unknown, Repr::F64);
                let nullish = self.is_nullish(src_unk.clone(), &Ty::Unknown);
                let (copy_bb, skip_src) = (self.fresh(), self.fresh());
                self.terminate(Term::If { cond: nullish, then: skip_src, else_: copy_bb });
                self.start(copy_bb);
                let keys = self.own_keys(&src_unk, &Ty::Unknown, span)?;
                let kbase = keys.local().expect("keys local");
                let getter = self.property_getter(&Ty::Unknown)?;
                self.each_index(&keys, |b, index| {
                    let key = b.into_temp(
                        RValue::Load(Place::Index { base: kbase, index: Box::new(index) }),
                        Ty::Str,
                        Repr::F64,
                    );
                    let val_rv = b.user_call(
                        getter.clone(),
                        vec![src_unk.clone(), key.clone(), Operand::Const(Const::Int(1))],
                        Ty::Unknown,
                        Repr::F64,
                    );
                    let val = b.into_temp(val_rv, Ty::Unknown, Repr::F64);
                    let call = b.rt_call(
                        "ts_function_property_set",
                        vec![
                            target.clone(),
                            key,
                            val,
                            Operand::Const(Const::ElemOps(Ty::Unknown)),
                        ],
                        Ty::Void,
                        Repr::Int,
                    );
                    b.emit(StmtKind::Eval(call));
                    Ok(())
                })?;
                self.terminate(Term::Goto(skip_src));
                self.start(skip_src);
            }
            return Ok(self.convert(RValue::Use(target), target_ty, target_r, &ty, Repr::F64));
        }
        if matches!(self.node_ty(first.node_id()).inner(), Ty::Iface(_)) {
            return self.assign_onto_view(&args, ty, span);
        }
        #[derive(Clone)]
        enum AssignSource {
            Layout { op: Operand, ty: Ty, owner: FieldOwner, literal: bool },
            View { op: Operand, idx: u32 },
            Dict { op: Operand, ty: Ty, elem: Ty },
        }
        // A literal written at the call is a new object with the properties
        // it names and no others, whatever a layout it shares with a
        // document may hold past its type elsewhere.
        let mut sources: Vec<AssignSource> = Vec::with_capacity(args.len());
        for (n, e) in args.iter().enumerate() {
            let (rv, at, ar) = self.expr(e)?;
            // A source held as a view is read through it, a property at a
            // time, since its layout is not the value's.
            if n > 0
                && let Ty::Iface(idx) = at.inner()
                && !self.a.is_method_shape(*idx)
            {
                let idx = *idx;
                sources.push(AssignSource::View { op: self.materialise(rv, at, ar), idx });
                continue;
            }
            if n > 0
                && let Ty::Dict(elem) = at.inner()
            {
                let elem = (**elem).clone();
                let sty = at.clone();
                sources.push(AssignSource::Dict { op: self.materialise(rv, at, ar), ty: sty, elem });
                continue;
            }
            let Some(owner) = self.layout_owner(&at) else {
                return err(self.file, span, format!("`Object.assign` needs an object with a declared layout, got `{at}`"));
            };
            let o = self.materialise(rv, at.clone(), ar);
            if o.local().is_none() {
                return err(self.file, span, "an `Object.assign` argument has to be in a local");
            }
            let fresh = matches!(e.without_parentheses(), Expression::ObjectExpression(_));
            sources.push(AssignSource::Layout { op: o, ty: at, owner, literal: fresh });
        }
        let AssignSource::Layout { op: target, ty: tty, owner: towner, .. } = sources[0].clone() else {
            unreachable!("first `Object.assign` argument is lowered as a layout");
        };
        if ty.inner() == tty.inner() {
            for source in &sources[1..] {
                match source {
                    AssignSource::Layout { op: src, owner: sowner, literal: fresh, .. } => {
                        self.assign_into(&target, &towner, src, sowner, *fresh, span)?;
                    }
                    AssignSource::View { op: src, idx } => {
                        self.assign_viewed_into(&target, &towner, src, *idx, span)?;
                    }
                    AssignSource::Dict { op: src, ty: sty, elem } => {
                        self.assign_dict_into(&target, &towner, src, sty, elem, span)?;
                    }
                }
            }
            return Ok((RValue::Use(target), ty, Repr::F64));
        }
        if !matches!(first.without_parentheses(), Expression::ObjectExpression(_))
            && !self.assign_target_unaliased(first, span)
        {
            return err(
                self.file,
                span,
                "`Object.assign` here would answer a new object where node writes into \
                 yours: a source brings a property the target has not got, so the target \
                 has to be an object literal written at the call",
            );
        }
        let (Ty::Shape(oi) | Ty::Iface(oi)) = ty.inner().clone() else {
            return err(self.file, span, "`Object.assign` should answer a layout");
        };
        let Some(out) = self.a.shapes.get(oi as usize).cloned() else {
            return err(self.file, span, "unknown object layout");
        };
        // A source whose values were made in more than one order hands its
        // new properties over in whichever this one was, and the new object's
        // layout has one order for them. Where the orders differ about those
        // properties, the answer would be the source's as it runs.
        let mut before: Vec<String> = Vec::new();
        for source in sources.iter().filter(|_| !out.ordered) {
            match source {
                AssignSource::Layout { owner: FieldOwner::Shape(si), .. } => {
                    let sh = &self.a.shapes[*si as usize];
                    for order in &sh.key_orders {
                        let fresh: Vec<&String> = order.iter().filter(|n| !before.contains(n)).collect();
                        let laid: Vec<&String> = out.keys.iter().filter(|n| fresh.contains(n)).collect();
                        if fresh != laid {
                            return err(
                                self.file,
                                span,
                                "`Object.assign` into a new object from a value whose layout was made in more \
                                 than one property order is not built: the new object's order would be the \
                                 source's, known only as it runs",
                            );
                        }
                    }
                    before.extend(sh.fields.iter().map(|f| f.name.clone()));
                }
                AssignSource::View { idx, .. } => {
                    if let Some(sh) = self.a.shapes.get(*idx as usize) {
                        before.extend(sh.fields.iter().filter(|f| !f.may_be_absent()).map(|f| f.name.clone()));
                    }
                }
                AssignSource::Layout { .. } | AssignSource::Dict { .. } => {}
            }
        }
        let mut values: Vec<Option<Operand>> = vec![None; out.fields.len()];
        let mut written = crate::mir::Presence::default();
        let mut spread: Vec<(Operand, Vec<(u32, u32)>)> = Vec::new();
        let mut steps: Vec<crate::mir::LogStep> = Vec::new();
        let mut came: Vec<crate::build::open::Came> = Vec::new();
        let keeps = crate::infer::shape_rest_slot(self.a, oi).is_some();
        for (src_idx, source) in sources.iter().enumerate() {
            match source {
                AssignSource::View { op: src, idx: view } => {
                    let view = *view;
                    let inner = Ty::Iface(view);
                    if keeps || self.a.shapes[view as usize].fields.iter().any(|f| f.may_be_absent()) {
                        let mut later = vec![false; out.fields.len()];
                        for next in &sources[src_idx + 1..] {
                            let next_fields = match next {
                                AssignSource::Layout { owner: FieldOwner::Shape(nsi), .. } => {
                                    self.a.shapes.get(*nsi as usize).map(|sh| sh.fields.as_slice())
                                }
                                AssignSource::Layout { owner: FieldOwner::Class(c), .. } => {
                                    self.a.classes.get(c).map(|ci| ci.fields.as_slice())
                                }
                                AssignSource::View { idx: nvi, .. } => {
                                    self.a.shapes.get(*nvi as usize).map(|sh| sh.fields.as_slice())
                                }
                                _ => None,
                            };
                            if let Some(fields) = next_fields {
                                for f in fields.iter().filter(|f| !f.may_be_absent()) {
                                    if let Some((at, _)) = out.field(&f.name) {
                                        later[at] = true;
                                    }
                                }
                            }
                        }
                        let first = spread.len();
                        let gave = self.spread_view(src, view, &out, &later, &mut values, &mut spread, span)?;
                        if out.ordered {
                            for f in self.a.enumerable_fields(&inner).unwrap_or_default() {
                                let Some(at) = out.fields.iter().position(|g| g.name == f.name) else { continue };
                                let carried = spread[first..]
                                    .iter()
                                    .position(|(_, bits)| bits.iter().any(|(_, field)| *field == at as u32));
                                steps.push(match carried {
                                    Some(word) => crate::mir::LogStep::Carried {
                                        word: (first + word) as u32,
                                        bit: 0,
                                        field: at as u32,
                                    },
                                    None => crate::mir::LogStep::Key(at as u32),
                                });
                            }
                        }
                        let members = &self.a.shapes[view as usize].fields;
                        for (at, want) in out.fields.iter().enumerate() {
                            if !want.may_be_absent() && members.iter().any(|m| m.name == want.name) {
                                written.set(at);
                            }
                        }
                        if keeps {
                            came.push(gave);
                        }
                        continue;
                    }
                    for f in self.a.enumerable_fields(&inner).unwrap_or_default() {
                        let Some(at) = out.fields.iter().position(|g| g.name == f.name) else {
                            continue;
                        };
                        let (rv, t, r) = self.member_value(src.clone(), &inner, &f.name, &f.ty)?;
                        let want = out.fields[at].clone();
                        let (rv, t, r) = self.convert(rv, t, r, &want.ty, want.repr);
                        values[at] = Some(self.materialise(rv, t, r));
                        written.set(at);
                        steps.push(crate::mir::LogStep::Key(at as u32));
                        came.push(crate::build::open::Came::Key(want.name));
                    }
                }
                AssignSource::Layout { op: src, ty: sty, owner: sowner, .. } => {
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
                    if let Some(found) = self.wider_extra(si, &out.fields) {
                        return self.refuse_wider_copy("`Object.assign` from", si, found, span);
                    }
                    if out.ordered {
                        self.spread_log(base, si, &out, &mut steps, &mut spread);
                    }
                    let mut carried: Vec<(u32, u32)> = Vec::new();
                    for (j, f) in sshape.fields.iter().enumerate() {
                        let Some(at) = out.fields.iter().position(|g| g.name == f.name) else { continue };
                        carried.push((j as u32, at as u32));
                        let want = out.fields[at].clone();
                        let prev = values[at].clone();
                        values[at] = Some(self.spread_field(base, si, j as u32, f, &want, prev, span)?);
                    }
                    self.carried_presence(base, si, carried, &mut written, &mut spread);
                    // What a source holds past its own type goes with the rest, a
                    // property the new object declares into its field.
                    if keeps && self.may_hold_rest(si) {
                        for (at, want) in out.fields.iter().enumerate() {
                            if sshape.field(&want.name).is_some() {
                                continue;
                            }
                            let (held, has) = self.spread_undeclared(src, si, want, values[at].clone())?;
                            values[at] = Some(held);
                            if want.may_be_absent() {
                                spread.push((has, vec![(0, at as u32)]));
                            }
                        }
                    }
                    came.push(crate::build::open::Came::Layout { source: src.clone(), shape: si });
                }
                AssignSource::Dict { ty: sty, .. } => {
                    return err(
                        self.file,
                        span,
                        format!("`Object.assign` cannot merge a `{sty}` into a new object: only a structural layout is spread here"),
                    );
                }
            }
        }
        if out.ordered {
            written.log = Some(steps);
        }
        let fields: Vec<Operand> = values
            .into_iter()
            .enumerate()
            .map(|(i, v)| v.unwrap_or_else(|| zero_of(&out.fields[i].ty, out.fields[i].repr)))
            .collect();
        let object = RValue::Object { shape: oi, fields, present: written, spread, on_stack: false };
        let built_ty = Ty::Shape(oi);
        if keeps && self.brings_rest(&came) {
            let made = self.into_temp(object, built_ty.clone(), Repr::F64);
            self.carry_rest(&made, oi, &came)?;
            return Ok(self.convert(RValue::Use(made), built_ty, Repr::F64, &ty, Repr::F64));
        }
        Ok(self.convert(object, built_ty, Repr::F64, &ty, Repr::F64))
    }

    /// Copy enumerable own properties from an `unknown` source (skipping nullish
    /// Whether `first` in `Object.assign(first, ...)` refers to an unaliased
    /// object that is never observed after this call, so allocating the merged
    /// layout is observationally identical to mutating `first` in place.
    fn assign_target_unaliased(&self, first: &'a Expression<'a>, assign_span: Span) -> bool {
        use oxc_ast::AstKind;
        use oxc_span::GetSpan;
        let Expression::Identifier(id) = first.without_parentheses() else {
            return false;
        };
        let unit = self.graph.unit(self.file);
        let scoping = unit.semantic.scoping();
        let nodes = unit.semantic.nodes();
        let Some(local_id) = unit.local_node_id(id.node_id()) else { return false };
        let Some(ref_id) = id.reference_id.get() else { return false };
        let Some(sym) = scoping.get_reference(ref_id).symbol_id() else { return false };
        let decl_node = scoping.symbol_declaration(sym);

        // Find the enclosing function/block scope of `decl_node` and verify
        // `assign_span` is not inside a loop or nested function relative to it.
        let mut cur = nodes.parent_id(local_id);
        let enclosing_fn = loop {
            match nodes.kind(cur) {
                AstKind::ForStatement(_)
                | AstKind::WhileStatement(_)
                | AstKind::DoWhileStatement(_)
                | AstKind::ForInStatement(_)
                | AstKind::ForOfStatement(_) => return false,
                AstKind::Function(f) => break Some((cur, f.span)),
                AstKind::ArrowFunctionExpression(a) => break Some((cur, a.span)),
                AstKind::Program(_) => break None,
                _ => {
                    let next = nodes.parent_id(cur);
                    if next == cur {
                        break None;
                    }
                    cur = next;
                }
            }
        };
        let Some((fn_node, fn_span)) = enclosing_fn else { return false };
        if !fn_span.contains_inclusive(nodes.kind(decl_node).span()) {
            return false;
        }

        // Check whether a module-private helper inspects parameter `pidx` without
        // storing, returning, or passing it to unknown code (e.g. `aobject(x, label)`).
        let helper_is_readonly = |callee_sym: oxc_syntax::symbol::SymbolId, pidx: usize| -> bool {
            let hdecl = scoping.symbol_declaration(callee_sym);
            let params_and_body: Option<(&FormalParameters<'_>, Span)> = match nodes.kind(hdecl) {
                AstKind::Function(f) => f.body.as_ref().map(|b| (&*f.params, b.span)),
                AstKind::VariableDeclarator(v) => match v.init.as_ref().map(|e| e.without_parentheses()) {
                    Some(Expression::ArrowFunctionExpression(a)) => Some((&*a.params, a.body.span())),
                    Some(Expression::FunctionExpression(f)) => f.body.as_ref().map(|b| (&*f.params, b.span)),
                    _ => None,
                },
                _ => None,
            };
            let Some((params, body_span)) = params_and_body else { return false };
            let Some(param) = params.items.get(pidx) else { return false };
            let BindingPattern::BindingIdentifier(pid) = &param.pattern else { return false };
            let Some(psym) = pid.symbol_id.get() else { return false };
            scoping.get_resolved_references(psym).all(|r| {
                if r.is_write() {
                    return false;
                }
                let n = r.node_id();
                if !body_span.contains_inclusive(nodes.kind(n).span()) {
                    return false;
                }
                let mut p = nodes.parent_id(n);
                while matches!(
                    nodes.kind(p),
                    AstKind::ParenthesizedExpression(_)
                        | AstKind::TSAsExpression(_)
                        | AstKind::TSTypeAssertion(_)
                        | AstKind::TSNonNullExpression(_)
                ) {
                    p = nodes.parent_id(p);
                }
                match nodes.kind(p) {
                    AstKind::UnaryExpression(u) => matches!(u.operator, UnaryOperator::Typeof | UnaryOperator::LogicalNot),
                    AstKind::BinaryExpression(b) => matches!(
                        b.operator,
                        BinaryOperator::StrictEquality
                            | BinaryOperator::StrictInequality
                            | BinaryOperator::Equality
                            | BinaryOperator::Inequality
                    ),
                    AstKind::CallExpression(call) => matches!(
                        call.callee.without_parentheses(),
                        Expression::StaticMemberExpression(m)
                            if matches!(m.object.without_parentheses(), Expression::Identifier(o) if o.name == "Array")
                                && m.property.name == "isArray"
                    ),
                    _ => false,
                }
            })
        };

        // Every reference to `sym` must be on or before `assign_span`, read-only,
        // and any reference before `assign_span` must not escape `sym`.
        for r in scoping.get_resolved_references(sym) {
            if r.is_write() {
                return false;
            }
            let rnode = r.node_id();
            let rspan = nodes.kind(rnode).span();
            if rspan.end > assign_span.end {
                return false;
            }
            if rspan == id.span {
                continue;
            }
            if rspan.start >= assign_span.start {
                return false;
            }
            let mut p = nodes.parent_id(rnode);
            while matches!(
                nodes.kind(p),
                AstKind::ParenthesizedExpression(_)
                    | AstKind::TSAsExpression(_)
                    | AstKind::TSTypeAssertion(_)
                    | AstKind::TSNonNullExpression(_)
            ) {
                p = nodes.parent_id(p);
            }
            let safe_pre_use = match nodes.kind(p) {
                AstKind::UnaryExpression(u) => matches!(u.operator, UnaryOperator::Typeof | UnaryOperator::LogicalNot),
                AstKind::BinaryExpression(b) => matches!(
                    b.operator,
                    BinaryOperator::StrictEquality
                        | BinaryOperator::StrictInequality
                        | BinaryOperator::Equality
                        | BinaryOperator::Inequality
                ),
                AstKind::CallExpression(call) => {
                    let arg_idx = call.arguments.iter().position(|a| {
                        a.as_expression().is_some_and(|e| e.span().contains_inclusive(rspan))
                    });
                    match (call.callee.without_parentheses(), arg_idx) {
                        (Expression::Identifier(cid), Some(pidx)) => cid
                            .reference_id
                            .get()
                            .and_then(|rid| scoping.get_reference(rid).symbol_id())
                            .is_some_and(|csym| helper_is_readonly(csym, pidx)),
                        _ => false,
                    }
                }
                _ => false,
            };
            if !safe_pre_use {
                return false;
            }
        }

        // Verify origin: local fresh object literal, or parameter of a
        // module-private function whose every call passes a fresh object literal.
        match nodes.kind(decl_node) {
            AstKind::VariableDeclarator(v) => v
                .init
                .as_ref()
                .is_some_and(|e| matches!(e.without_parentheses(), Expression::ObjectExpression(_))),
            AstKind::FormalParameter(_) => {
                let AstKind::Function(func) = nodes.kind(fn_node) else { return false };
                let Some(pidx) = func.params.items.iter().position(|p| {
                    matches!(&p.pattern, BindingPattern::BindingIdentifier(pid) if pid.symbol_id.get() == Some(sym))
                }) else {
                    return false;
                };
                let Some(fsym) = func.id.as_ref().and_then(|fid| fid.symbol_id.get()) else {
                    return false;
                };
                // Must be a non-exported function in this module.
                let fparent = nodes.parent_id(fn_node);
                if matches!(
                    nodes.kind(fparent),
                    AstKind::ExportNamedDeclaration(_) | AstKind::ExportDefaultDeclaration(_)
                ) {
                    return false;
                }
                let mut saw_call = false;
                for fr in scoping.get_resolved_references(fsym) {
                    let fnode = fr.node_id();
                    let p = nodes.parent_id(fnode);
                    let AstKind::CallExpression(call) = nodes.kind(p) else {
                        return false;
                    };
                    if !call.callee.span().contains_inclusive(nodes.kind(fnode).span()) {
                        return false;
                    }
                    let Some(arg) = call.arguments.get(pidx).and_then(|a| a.as_expression()) else {
                        return false;
                    };
                    if !matches!(arg.without_parentheses(), Expression::ObjectExpression(_)) {
                        return false;
                    }
                    saw_call = true;
                }
                saw_call
            }
            _ => false,
        }
    }

    /// and primitives) into a `Record<string, unknown>` target.
    fn unknown_into_record(&mut self, target: &Operand, source: &Operand, span: Span) -> R<()> {
        let nullish = self.is_nullish(source.clone(), &Ty::Unknown);
        let (skip, copy) = (self.fresh(), self.fresh());
        self.terminate(Term::If { cond: nullish, then: skip, else_: copy });
        self.start(copy);
        let keys = self.own_keys(source, &Ty::Unknown, span)?;
        let kbase = keys.local().expect("keys local");
        let getter = self.property_getter(&Ty::Unknown)?;
        self.each_index(&keys, |b, index| {
            let key = b.into_temp(
                RValue::Load(Place::Index { base: kbase, index: Box::new(index) }),
                Ty::Str,
                Repr::F64,
            );
            let val_rv = b.user_call(
                getter.clone(),
                vec![source.clone(), key.clone(), Operand::Const(Const::Int(1))],
                Ty::Unknown,
                Repr::F64,
            );
            let val = b.into_temp(val_rv, Ty::Unknown, Repr::F64);
            b.dict_set(target.clone(), key, val);
            Ok(())
        })?;
        self.terminate(Term::Goto(skip));
        self.start(skip);
        Ok(())
    }

    fn copy_source_into_unknown_record(
        &mut self,
        target: &Operand,
        source: &Operand,
        source_ty: &Ty,
        source_repr: Repr,
        span: Span,
    ) -> R<()> {
        if matches!(source_ty.inner(), Ty::Null | Ty::Undef | Ty::Void) {
            return Ok(());
        }
        let join = if source_ty.is_opt() && !matches!(source_ty.inner(), Ty::Unknown | Ty::Any) {
            let absent = self.is_nullish(source.clone(), source_ty);
            let copy = self.fresh();
            let join = self.fresh();
            self.terminate(Term::If { cond: absent, then: join, else_: copy });
            self.start(copy);
            Some(join)
        } else {
            None
        };
        match source_ty.inner() {
            Ty::Dict(v) if matches!(v.inner(), Ty::Unknown) => {
                let copy = self.rt_call("ts_map_extend", vec![target.clone(), source.clone()], Ty::Void, Repr::Int);
                self.emit(StmtKind::Eval(copy));
            }
            Ty::Shape(si) => {
                self.layout_into_record(target, source, *si, &Ty::Unknown, span)?;
            }
            _ => {
                let (rv, _, _) = self.convert(RValue::Use(source.clone()), source_ty.clone(), source_repr, &Ty::Unknown, Repr::F64);
                let src_unk = self.materialise(rv, Ty::Unknown, Repr::F64);
                self.unknown_into_record(target, &src_unk, span)?;
            }
        }
        if let Some(join) = join {
            self.terminate(Term::Goto(join));
            self.start(join);
        }
        Ok(())
    }

    fn assign_described_helper(&mut self) -> R<String> {
        if let Some(name) = &self.assign_described {
            return Ok(name.clone());
        }
        let name = "ts.assign.described".to_string();
        self.assign_described = Some(name.clone());
        if self.defer_witnesses {
            self.defer_helper(crate::build::DeferredHelper::AssignDescribed {
                name: name.clone(),
            });
            return Ok(name);
        }
        match self.build_assign_described_body(&name) {
            Ok(body) => {
                self.extra.push(body);
                Ok(name)
            }
            Err(e) => {
                self.assign_described = None;
                Err(e)
            }
        }
    }

    pub(in crate::build) fn build_assign_described_body(&mut self, name: &str) -> R<Body> {
        let saved = self.swap_out();
        let saved_unwind_entry = std::mem::take(&mut self.unwind_entry);
        self.body = Body::new(name.to_string(), (Ty::Void, Repr::Int));
        self.body.small = true;
        let target_l = self.body.new_local(Ty::Unknown, Repr::F64, None);
        let source_l = self.body.new_local(Ty::Unknown, Repr::F64, None);
        self.body.params.extend([target_l, source_l]);
        let entry = self.fresh();
        self.start_entry(entry);
        let target = Operand::Copy(Place::Local(target_l));
        let source = Operand::Copy(Place::Local(source_l));
        let built = (|| -> R<()> {
            let nullish = self.is_nullish(source.clone(), &Ty::Unknown);
            let (skip, copy) = (self.fresh(), self.fresh());
            self.terminate(Term::If { cond: nullish, then: skip, else_: copy });
            self.start(skip);
            self.terminate(Term::Return(None));
            self.start(copy);

            let keys = self.own_keys(&source, &Ty::Unknown, Span::default())?;
            let kbase = keys.local().expect("keys local");
            let getter = self.property_getter(&Ty::Unknown)?;

            let dict_ty = Ty::Dict(Arc::new(Ty::Unknown));
            if let Some((_, dict_tag)) = self.a.slot_of(&Ty::Unknown, &dict_ty) {
                let tag = self.into_temp(RValue::SumTag(target.clone()), Ty::Num, Repr::Int);
                let is_dict = self.into_temp(
                    RValue::Binary(BinOp::Eq, tag, Operand::Const(Const::Int(i64::from(dict_tag)))),
                    Ty::Bool,
                    Repr::Int,
                );
                let (dict_bb, non_dict_bb) = (self.fresh(), self.fresh());
                self.terminate(Term::If { cond: is_dict, then: dict_bb, else_: non_dict_bb });
                self.start(dict_bb);
                let target_dict = self.tagged_member_read(&Ty::Unknown, &dict_ty, target.clone(), Repr::F64);
                self.each_index(&keys, |b, index| {
                    let key = b.into_temp(
                        RValue::Load(Place::Index { base: kbase, index: Box::new(index) }),
                        Ty::Str,
                        Repr::F64,
                    );
                    let val_rv = b.user_call(
                        getter.clone(),
                        vec![source.clone(), key.clone(), Operand::Const(Const::Int(1))],
                        Ty::Unknown,
                        Repr::F64,
                    );
                    let val = b.into_temp(val_rv, Ty::Unknown, Repr::F64);
                    b.dict_set(target_dict.clone(), key, val);
                    Ok(())
                })?;
                self.terminate(Term::Return(None));
                self.start(non_dict_bb);
            }

            let dtag = self.desc_tag(&Ty::Unknown);
            let is_fn = self.into_temp(
                RValue::DescIs {
                    value: target.clone(),
                    ask: crate::mir::DescAsk::Word("function"),
                    tag: dtag,
                },
                Ty::Bool,
                Repr::Int,
            );
            let (fn_bb, other_bb) = (self.fresh(), self.fresh());
            self.terminate(Term::If { cond: is_fn, then: fn_bb, else_: other_bb });
            self.start(fn_bb);
            let any_fn = Ty::Fn(Arc::new(crate::ty::FnTy::any_fn()));
            let fn_obj = self.into_temp(
                RValue::SumGet {
                    value: target.clone(),
                    ty: any_fn.clone(),
                    slot: crate::ty::SumSlot::Desc,
                },
                any_fn,
                Repr::F64,
            );
            self.each_index(&keys, |b, index| {
                let key = b.into_temp(
                    RValue::Load(Place::Index { base: kbase, index: Box::new(index) }),
                    Ty::Str,
                    Repr::F64,
                );
                let val_rv = b.user_call(
                    getter.clone(),
                    vec![source.clone(), key.clone(), Operand::Const(Const::Int(1))],
                    Ty::Unknown,
                    Repr::F64,
                );
                let val = b.into_temp(val_rv, Ty::Unknown, Repr::F64);
                let call = b.rt_call(
                    "ts_function_property_set",
                    vec![fn_obj.clone(), key, val, Operand::Const(Const::ElemOps(Ty::Unknown))],
                    Ty::Void,
                    Repr::Int,
                );
                b.emit(StmtKind::Eval(call));
                Ok(())
            })?;
            self.terminate(Term::Return(None));

            self.start(other_bb);
            let done = self.fresh();
            self.desc_switch(
                &target,
                Some(&Ty::Unknown),
                done,
                |b, t| match t {
                    Ty::Shape(si) => {
                        crate::infer::shape_rest_slot(b.a, *si).is_some()
                            || !b.a.shapes[*si as usize].fields.is_empty()
                    }
                    Ty::Class(_) => true,
                    _ => false,
                },
                |b, obj, holder| {
                    let setter = match holder {
                        Ty::Shape(si) if crate::infer::shape_rest_slot(b.a, *si).is_some() => {
                            b.layout_setter(*si)?
                        }
                        Ty::Shape(si) => b.shape_declared_setter(*si)?,
                        Ty::Class(c) if crate::infer::class_rest_slot(b.a, c).is_some() => {
                            b.class_setter(c)?
                        }
                        Ty::Class(c) => b.class_declared_setter(c)?,
                        _ => return Ok(()),
                    };
                    b.each_index(&keys, |b, index| {
                        let key = b.into_temp(
                            RValue::Load(Place::Index { base: kbase, index: Box::new(index) }),
                            Ty::Str,
                            Repr::F64,
                        );
                        let val_rv = b.user_call(
                            getter.clone(),
                            vec![source.clone(), key.clone(), Operand::Const(Const::Int(1))],
                            Ty::Unknown,
                            Repr::F64,
                        );
                        let val = b.into_temp(val_rv, Ty::Unknown, Repr::F64);
                        let call = b.user_call(setter.clone(), vec![obj.clone(), key, val], Ty::Void, Repr::Int);
                        b.emit(StmtKind::Eval(call));
                        Ok(())
                    })
                },
            )?;
            self.terminate(Term::Goto(done));
            self.start(done);
            self.terminate(Term::Return(None));
            Ok(())
        })();
        let body = std::mem::replace(&mut self.body, Body::new(String::new(), (Ty::Void, Repr::Int)));
        self.unwind_entry = saved_unwind_entry;
        self.swap_in(saved);
        built?;
        Ok(body)
    }

    /// Outlined helper that copies a single layout's own fields (and any open
    /// rest entries) into an existing `Record<string, unknown>`, without
    /// dispatching over widened layouts.
    pub(in crate::build) fn spread_own_layout_helper(&mut self, layout: u32) -> R<String> {
        if let Some(name) = self.spread_own_layout_helpers.get(&layout) {
            return Ok(name.clone());
        }
        let name = format!("ts.unknown.spread_own.s{layout}");
        self.spread_own_layout_helpers.insert(layout, name.clone());
        let record = Ty::Dict(Arc::new(Ty::Unknown));
        let saved = self.swap_out();
        let saved_unwind_entry = std::mem::take(&mut self.unwind_entry);
        self.body = Body::new(name.clone(), (Ty::Void, Repr::Int));
        self.body.small = true;
        let dst_l = self.body.new_local(record, Repr::F64, None);
        let raw_l = self.body.new_local(Ty::Shape(layout), Repr::F64, None);
        self.body.params.extend([dst_l, raw_l]);
        let entry = self.fresh();
        self.start_entry(entry);
        let dst = Operand::Copy(Place::Local(dst_l));
        let raw = Operand::Copy(Place::Local(raw_l));
        let built = self.layout_record_entries(&dst, &raw, layout, &Ty::Unknown, Span::default());
        self.terminate(Term::Return(None));
        let body = std::mem::replace(&mut self.body, Body::new(String::new(), (Ty::Void, Repr::Int)));
        self.unwind_entry = saved_unwind_entry;
        self.swap_in(saved);
        if let Err(e) = built {
            self.spread_own_layout_helpers.remove(&layout);
            return Err(e);
        }
        self.extra.push(body);
        Ok(name)
    }

    /// A layout's own properties set on a record, in the order the layout's
    /// value was made in, a property it records as absent left out.
    pub(in crate::build) fn layout_into_record(&mut self, target: &Operand, source: &Operand, slot: u32, value_ty: &Ty, span: Span) -> R<()> {
        let record = Ty::Dict(Arc::new(value_ty.clone()));
        let outline_unknown = matches!(value_ty.inner(), Ty::Unknown | Ty::Any)
            && self.a.widened.get(&slot).is_some_and(|ws| ws.iter().any(|w| *w != slot));
        self.each_widened(source, slot, |b, value, layout| {
            if let Some((name, got)) = b.wider_misfit(slot, layout, value_ty) {
                return err(b.file, span, widened_misfit("copying", b.a, slot, layout, &name, &got, &record));
            }
            if outline_unknown {
                let helper = b.spread_own_layout_helper(layout)?;
                let call = b.user_call(helper, vec![target.clone(), value], Ty::Void, Repr::Int);
                b.emit(StmtKind::Eval(call));
                Ok(())
            } else {
                b.layout_record_entries(target, &value, layout, value_ty, span)
            }
        })
    }

    fn layout_record_entries(&mut self, target: &Operand, source: &Operand, si: u32, value_ty: &Ty, span: Span) -> R<()> {
        let Some(base) = source.local() else {
            return err(self.file, span, "an `Object.assign` source has to be in a local");
        };
        let shape = self.a.shapes[si as usize].clone();
        let owner = FieldOwner::Shape(si);
        let fresh = self.rt_call("ts_map_is_empty", vec![target.clone()], Ty::Bool, Repr::Int);
        let fresh = self.into_temp(fresh, Ty::Bool, Repr::Int);
        self.each_key_order(base, si, |b, entry| {
            let keys = match entry {
                Entry::Declared(keys, _) => keys,
                Entry::Other { key, value } => {
                    let held = if matches!(value_ty, Ty::Unknown | Ty::Any) {
                        value
                    } else {
                        b.narrowed_slot(RValue::Use(value), value_ty, Repr::F64)?
                    };
                    b.dict_set_hint(target.clone(), key, held, fresh.clone());
                    return Ok(());
                }
            };
            for name in keys {
                let Some((i, f)) = shape.field(name) else { continue };
                let join = b.is_present(base, &owner, i as u32).map(|cond| {
                    let (copy, join) = (b.fresh(), b.fresh());
                    b.terminate(Term::If { cond, then: copy, else_: join });
                    b.start(copy);
                    join
                });
                let load = RValue::Load(Place::Field { base, index: i as u32, owner: owner.clone() });
                let (rv, t, r) = b.convert(load, f.ty.clone(), f.repr, value_ty, Repr::F64);
                let value = b.materialise(rv, t, r);
                let key = Operand::Const(Const::Str(b.intern(name)));
                b.dict_set_hint(target.clone(), key, value, fresh.clone());
                if let Some(join) = join {
                    b.terminate(Term::Goto(join));
                    b.start(join);
                }
            }
            Ok(())
        })
    }

    /// A source held as a view of layout `idx`, written into the target a
    /// property at a time, each read through the view and stored only where
    /// the value it views has it.
    /// `Object.assign` into an object held as a view: each property of each
    /// source written through the view's table, which stores one the view
    /// does not declare with the properties past the value's type, and the
    /// object itself the answer, as node's is.
    fn assign_onto_view(&mut self, args: &[&'a Expression<'a>], ty: Ty, span: Span) -> R<(RValue, Ty, Repr)> {
        let mut values = Vec::new();
        for (index, expression) in args.iter().enumerate() {
            let (rv, at, ar) = self.expr(expression)?;
            let value = self.materialise(rv, at.clone(), ar);
            let impure = self.rest_impure(args[index + 1..].iter().map(|e| Some(*e)));
            let value = self.snapshot(value, &at, ar, impure);
            values.push((value, at));
        }
        let (target, tty) = values[0].clone();
        self.require_property_receiver(target.clone());
        let tview = match tty.inner() {
            Ty::Iface(v) => Some(*v),
            _ => None,
        };
        for ((source, sty), expression) in values.into_iter().zip(args).skip(1) {
            if matches!(sty.inner(), Ty::Null | Ty::Undef | Ty::Void) {
                continue;
            }
            if let Some(tview) = tview
                && let Ty::Iface(sview) = sty.inner().clone()
            {
                let join = if sty.is_opt() {
                    let absent = self.is_nullish(source.clone(), &sty);
                    let (copy, join) = (self.fresh(), self.fresh());
                    self.terminate(Term::If { cond: absent, then: join, else_: copy });
                    self.start(copy);
                    Some(join)
                } else {
                    None
                };
                let names_ty = Ty::Array(Arc::new(Ty::Str));
                let names = self.view_keys(source.clone(), sview);
                let names = self.into_temp(names, names_ty, Repr::F64);
                let kbase = names.local().expect("a temporary is a local");
                self.each_index(&names, |b, index| {
                    let key = b.into_temp(
                        RValue::Load(Place::Index { base: kbase, index: Box::new(index) }),
                        Ty::Str,
                        Repr::F64,
                    );
                    let val = b.view_index_get(source.clone(), sview, key.clone());
                    let val = b.into_temp(val, Ty::Unknown, Repr::F64);
                    b.view_index_set(target.clone(), tview, key, val);
                    Ok(())
                })?;
                if let Some(join) = join {
                    self.terminate(Term::Goto(join));
                    self.start(join);
                }
                continue;
            }
            if let Some(tview) = tview
                && let Ty::Dict(elem) = sty.inner().clone()
            {
                if *elem == Ty::Never {
                    continue;
                }
                let join = if sty.is_opt() {
                    let absent = self.is_nullish(source.clone(), &sty);
                    let (copy, join) = (self.fresh(), self.fresh());
                    self.terminate(Term::If { cond: absent, then: join, else_: copy });
                    self.start(copy);
                    Some(join)
                } else {
                    None
                };
                let names_ty = Ty::Array(Arc::new(Ty::Str));
                let names = self.rt_call("ts_record_keys", vec![source.clone()], names_ty.clone(), Repr::F64);
                let names = self.into_temp(names, names_ty, Repr::F64);
                let kbase = names.local().expect("a temporary is a local");
                self.each_index(&names, |b, index| {
                    let key = b.into_temp(
                        RValue::Load(Place::Index { base: kbase, index: Box::new(index) }),
                        Ty::Str,
                        Repr::F64,
                    );
                    let raw = b.dict_get(source.clone(), key.clone(), &elem, (*elem).clone(), Repr::F64);
                    let (vr, vt, vrepr) = b.convert(raw, (*elem).clone(), Repr::F64, &Ty::Unknown, Repr::F64);
                    let val = b.materialise(vr, vt, vrepr);
                    b.view_index_set(target.clone(), tview, key, val);
                    Ok(())
                })?;
                if let Some(join) = join {
                    self.terminate(Term::Goto(join));
                    self.start(join);
                }
                continue;
            }
            let Some(owner) = self.layout_owner(&sty) else {
                return err(self.file, span, format!("`Object.assign` onto a view from a `{}` is not built", self.a.show(&sty)));
            };
            let Some(fields) = self.layout_fields(&owner) else {
                return err(self.file, span, "unknown object layout");
            };
            let Some(base) = source.local() else {
                return err(self.file, span, "an `Object.assign` argument has to be in a local");
            };
            let literal = matches!(expression.without_parentheses(), Expression::ObjectExpression(_));
            let one = |b: &mut Self, index: usize| -> R<()> {
                let field = &fields[index];
                let present = field.may_be_absent().then(|| b.is_present(base, &owner, index as u32)).flatten();
                let join = present.map(|cond| {
                    let (there, join) = (b.fresh(), b.fresh());
                    b.terminate(Term::If { cond, then: there, else_: join });
                    b.start(there);
                    join
                });
                let load = RValue::Load(Place::Field { base, index: index as u32, owner: owner.clone() });
                let value = b.materialise(load, field.ty.clone(), field.repr);
                let held = match tty.inner() {
                    Ty::Iface(view) => b.a.shapes[*view as usize].field(&field.name).map(|(_, f)| f.ty.clone()),
                    _ => None,
                };
                let held = held.unwrap_or(Ty::Unknown);
                let (rv, t, r) = b.convert(RValue::Use(value), field.ty.clone(), field.repr, &held, Repr::F64);
                let value = b.materialise(rv, t, r);
                b.member_store(target.clone(), &tty, &field.name, &held, value)?;
                if let Some(join) = join {
                    b.terminate(Term::Goto(join));
                    b.start(join);
                }
                Ok(())
            };
            // In the order the source defined its properties, which is the
            // order a property new to the target is added in.
            match &owner {
                FieldOwner::Shape(si) => self.each_key_order(base, *si, |b, entry| match entry {
                    Entry::Declared(keys, _) => {
                        for name in keys {
                            if let Some(index) = fields.iter().position(|f| &f.name == name) {
                                one(b, index)?;
                            }
                        }
                        Ok(())
                    }
                    Entry::Other { .. } if literal => Ok(()),
                    Entry::Other { .. } => err(
                        b.file,
                        span,
                        "`Object.assign` onto a view from a value holding properties its type does not declare is not built",
                    ),
                })?,
                _ => (0..fields.len()).try_for_each(|index| one(self, index))?,
            }
        }
        Ok(self.convert(RValue::Use(target), tty, Repr::F64, &ty, Repr::F64))
    }

    fn assign_viewed_into(&mut self, target: &Operand, towner: &FieldOwner, src: &Operand, idx: u32, span: Span) -> R<()> {
        let Some(tfields) = self.layout_fields(towner) else {
            return err(self.file, span, "unknown object layout");
        };
        let Some(tbase) = target.local() else {
            return err(self.file, span, "an `Object.assign` argument has to be in a local");
        };
        let is_error = matches!(
            towner,
            FieldOwner::Class(c) if crate::infer::Infer::derives_from(self.a, c, "Error")
        );
        let has_rest = match towner {
            FieldOwner::Class(c) => crate::infer::class_rest_slot(self.a, c).is_some(),
            FieldOwner::Shape(s) => crate::infer::shape_rest_slot(self.a, *s).is_some(),
            _ => false,
        };
        let view = Ty::Iface(idx);
        for f in self.a.shapes[idx as usize].fields.clone() {
            let at = tfields.iter().position(|g| g.name == f.name);
            if at.is_none() && !is_error && !has_rest && !f.may_be_absent() {
                return err(self.file, span, format!("`Object.assign`'s target has no property `{}`", f.name));
            }
            let check_presence = f.optional || (at.is_none() && f.may_be_absent());
            let join = if check_presence {
                self.require_property_receiver(src.clone());
                let key = Operand::Const(Const::Str(self.intern(&f.name)));
                let has = self.object_has_property(src.clone(), &view, key, at.is_some())?;
                let has = self.into_temp(has, Ty::Bool, Repr::Int);
                let (there, join) = (self.fresh(), self.fresh());
                self.terminate(Term::If { cond: has, then: there, else_: join });
                self.start(there);
                Some(join)
            } else {
                None
            };
            if let Some(at) = at {
                let want = tfields[at].clone();
                let (rv, t, r) = self.member_value(src.clone(), &view, &f.name, &f.ty)?;
                let (rv, t, r) = self.convert(rv, t, r, &want.ty, want.repr);
                let v = self.materialise(rv, t, r);
                self.emit(StmtKind::Assign(Place::Field { base: tbase, index: at as u32, owner: towner.clone() }, RValue::Use(v)));
            } else if is_error || has_rest {
                let (rv, t, r) = self.member_value(src.clone(), &view, &f.name, &f.ty)?;
                let (rv, t, r) = self.convert(rv, t, r, &Ty::Unknown, Repr::F64);
                let val_unk = self.materialise(rv, t, r);
                let key = Operand::Const(Const::Str(self.intern(&f.name)));
                if is_error {
                    let call = self.rt_call(
                        "ts_error_set_prop",
                        vec![target.clone(), key, val_unk],
                        Ty::Void,
                        Repr::Int,
                    );
                    self.emit(StmtKind::Eval(call));
                } else {
                    self.store_named(target, towner, key, val_unk, span)?;
                }
            } else {
                let fail = self.rt_call("ts_unknown_cast", vec![], Ty::Void, Repr::Int);
                self.emit(StmtKind::Eval(fail));
                self.terminate(Term::Unreachable);
                if let Some(join) = join {
                    self.start(join);
                }
                continue;
            }
            if let Some(join) = join {
                self.terminate(Term::Goto(join));
                self.start(join);
            }
        }
        Ok(())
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
        literal: bool,
        span: Span,
    ) -> R<()> {
        let (Some(tfields), Some(sfields)) = (self.layout_fields(towner), self.layout_fields(sowner))
        else {
            return err(self.file, span, "unknown object layout");
        };
        let (Some(tbase), Some(sbase)) = (target.local(), src.local()) else {
            return err(self.file, span, "an `Object.assign` argument has to be in a local");
        };
        let is_error = matches!(
            towner,
            FieldOwner::Class(c) if crate::infer::Infer::derives_from(self.a, c, "Error")
        );
        let has_rest = match towner {
            FieldOwner::Class(c) => crate::infer::class_rest_slot(self.a, c).is_some(),
            FieldOwner::Shape(s) => crate::infer::shape_rest_slot(self.a, *s).is_some(),
            _ => false,
        };
        if !is_error && !has_rest {
            for f in &sfields {
                if !tfields.iter().any(|g| g.name == f.name) && !f.may_be_absent() {
                    return err(self.file, span, format!("`Object.assign`'s target has no property `{}`", f.name));
                }
            }
        }
        if !is_error
            && let FieldOwner::Shape(si) = sowner
            && let Some(found) = self.wider_extra(*si, &tfields)
        {
            return self.refuse_wider_copy("`Object.assign` from", *si, found, span);
        }
        // Each property in the order the source defined it, since a
        // property new to the target goes to the end of its order in the
        // order the source hands them over.
        let one = |b: &mut Self, j: usize| -> R<()> {
            let f = &sfields[j];
            let at = tfields.iter().position(|g| g.name == f.name);
            let store = |b: &mut Self| -> R<()> {
                let load =
                    RValue::Load(Place::Field { base: sbase, index: j as u32, owner: sowner.clone() });
                if let Some(at) = at {
                    let want = tfields[at].clone();
                    let (rv, t, r) = b.convert(load, f.ty.clone(), f.repr, &want.ty, want.repr);
                    let v = b.materialise(rv, t, r);
                    b.emit(StmtKind::Assign(
                        Place::Field { base: tbase, index: at as u32, owner: towner.clone() },
                        RValue::Use(v),
                    ));
                    Ok(())
                } else {
                    let (rv, t, r) = b.convert(load, f.ty.clone(), f.repr, &Ty::Unknown, Repr::F64);
                    let val_unk = b.materialise(rv, t, r);
                    let key = Operand::Const(Const::Str(b.intern(&f.name)));
                    if is_error {
                        let call = b.rt_call(
                            "ts_error_set_prop",
                            vec![target.clone(), key, val_unk],
                            Ty::Void,
                            Repr::Int,
                        );
                        b.emit(StmtKind::Eval(call));
                        Ok(())
                    } else {
                        b.store_named(target, towner, key, val_unk, span)
                    }
                }
            };
            let optional = f.may_be_absent();
            let cond = optional.then(|| b.is_present(sbase, sowner, j as u32)).flatten();
            let unsupported_extra = at.is_none() && !is_error && !has_rest;
            match cond {
                None => {
                    if unsupported_extra {
                        let fail = b.rt_call("ts_unknown_cast", vec![], Ty::Void, Repr::Int);
                        b.emit(StmtKind::Eval(fail));
                        b.terminate(Term::Unreachable);
                        let dead = b.fresh();
                        b.start(dead);
                        Ok(())
                    } else {
                        store(b)
                    }
                }
                Some(cond) => {
                    let there = b.fresh();
                    let join = b.fresh();
                    b.terminate(Term::If { cond, then: there, else_: join });
                    b.start(there);
                    if unsupported_extra {
                        let fail = b.rt_call("ts_unknown_cast", vec![], Ty::Void, Repr::Int);
                        b.emit(StmtKind::Eval(fail));
                        b.terminate(Term::Unreachable);
                    } else {
                        store(b)?;
                        b.terminate(Term::Goto(join));
                    }
                    b.start(join);
                    Ok(())
                }
            }
        };
        if let FieldOwner::Shape(si) = sowner {
            self.each_key_order(sbase, *si, |b, entry| {
                let keys = match entry {
                    Entry::Declared(keys, _) => keys,
                    // What the source has past its type is the target's
                    // from here, under whichever of its properties the name
                    // is or with the ones its own type does not declare.
                    Entry::Other { .. } if literal => return Ok(()),
                    Entry::Other { key, value } if is_error => {
                        let call = b.rt_call(
                            "ts_error_set_prop",
                            vec![target.clone(), key, value],
                            Ty::Void,
                            Repr::Int,
                        );
                        b.emit(StmtKind::Eval(call));
                        return Ok(());
                    }
                    Entry::Other { key, value } => return b.store_named(target, towner, key, value, span),
                };
                for name in keys {
                    if let Some(j) = sfields.iter().position(|f| &f.name == name) {
                        one(b, j)?;
                    }
                }
                Ok(())
            })
        } else {
            (0..sfields.len()).try_for_each(|j| one(self, j))
        }
    }

    /// Copy every own string-keyed entry from a `Record<string, T>` source into
    /// a mutating `Object.assign` target (open class, `Error` subclass, or open
    /// shape).
    fn assign_dict_into(
        &mut self,
        target: &Operand,
        towner: &FieldOwner,
        src: &Operand,
        sty: &Ty,
        elem: &Ty,
        span: Span,
    ) -> R<()> {
        if *elem == Ty::Never {
            return Ok(());
        }
        let join = if sty.is_opt() {
            let absent = self.is_nullish(src.clone(), sty);
            let copy = self.fresh();
            let join = self.fresh();
            self.terminate(Term::If { cond: absent, then: join, else_: copy });
            self.start(copy);
            Some(join)
        } else {
            None
        };
        fn copy_entries<'a>(
            b: &mut Builder<'a>,
            src: &Operand,
            elem: &Ty,
            mut store: impl FnMut(&mut Builder<'a>, Operand, Operand) -> R<()>,
        ) -> R<()> {
            let names = Ty::Array(Arc::new(Ty::Str));
            let keys = b.rt_call("ts_record_keys", vec![src.clone()], names.clone(), Repr::F64);
            let keys = b.into_temp(keys, names, Repr::F64);
            let kbase = keys.local().expect("keys local");
            b.each_index(&keys, |b, index| {
                let key = b.into_temp(
                    RValue::Load(Place::Index { base: kbase, index: Box::new(index) }),
                    Ty::Str,
                    Repr::F64,
                );
                let raw = b.dict_get(src.clone(), key.clone(), elem, elem.clone(), Repr::F64);
                let (vr, vt, vrepr) = b.convert(raw, elem.clone(), Repr::F64, &Ty::Unknown, Repr::F64);
                let val_unk = b.materialise(vr, vt, vrepr);
                store(b, key, val_unk)
            })
        }
        match towner {
            FieldOwner::Class(cname) if crate::infer::class_rest_slot(self.a, cname).is_some() => {
                let plain_open = self
                    .a
                    .classes
                    .get(cname)
                    .is_some_and(|ci| ci.fields.is_empty() && ci.setters.is_empty());
                if plain_open && matches!(elem, Ty::Unknown | Ty::Any) {
                    let rest = self.open_class_rest(target, cname)?;
                    let copy = self.rt_call("ts_map_extend", vec![rest, src.clone()], Ty::Void, Repr::Int);
                    self.emit(StmtKind::Eval(copy));
                } else if plain_open {
                    let rest = self.open_class_rest(target, cname)?;
                    copy_entries(self, src, elem, |b, key, val_unk| {
                        b.dict_set(rest.clone(), key, val_unk);
                        Ok(())
                    })?;
                } else {
                    copy_entries(self, src, elem, |b, key, val_unk| {
                        b.store_named(target, towner, key, val_unk, span)
                    })?;
                }
            }
            FieldOwner::Class(cname) if crate::infer::Infer::derives_from(self.a, cname, "Error") => {
                copy_entries(self, src, elem, |b, key, val_unk| {
                    let call = b.rt_call(
                        "ts_error_set_prop",
                        vec![target.clone(), key, val_unk],
                        Ty::Void,
                        Repr::Int,
                    );
                    b.emit(StmtKind::Eval(call));
                    Ok(())
                })?;
            }
            FieldOwner::Shape(si) if crate::infer::shape_rest_slot(self.a, *si).is_some() => {
                copy_entries(self, src, elem, |b, key, val_unk| {
                    b.store_named(target, towner, key, val_unk, span)
                })?;
            }
            _ => {
                return err(
                    self.file,
                    span,
                    format!("`Object.assign` cannot copy `{sty}` into a fixed layout without dynamic property storage"),
                );
            }
        }
        if let Some(join) = join {
            self.terminate(Term::Goto(join));
            self.start(join);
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

impl<'a> Builder<'a> {
    /// An object-narrowed `unknown` as the record of `unknown` it reads as: a
    /// record as itself, a described box as the record of its layout's
    /// fields, through the box's type id the way the JSON writer reads one.
    fn open_record(&mut self, o: Operand, of: &Ty, span: Span) -> R<Operand> {
        let record = Ty::Dict(Arc::new(Ty::Unknown));
        let out = self.temp(record.clone(), Repr::F64);
        let done = self.fresh();
        let members = self.a.tagged_members(of).unwrap_or_default();
        let tag = self.into_temp(RValue::SumTag(o.clone()), Ty::Num, Repr::Int);
        let mut arms = Vec::new();
        let mut plan = Vec::new();
        for m in &members {
            let Some((_, t)) = self.a.slot_of(of, m) else { continue };
            let b = self.fresh();
            arms.push((Const::Int(i64::from(t)), b));
            plan.push((b, m.clone()));
        }
        let default = self.fresh();
        self.terminate(Term::Switch { scrutinee: tag, arms, default });
        for (b, m) in plan {
            self.start(b);
            if m == Ty::Described {
                let (rv, t, r) = self.convert(RValue::Use(o.clone()), of.clone(), Repr::F64, &Ty::Unknown, Repr::F64);
                let cell = self.materialise(rv, t, r);
                let fields = self.boxed_fields(&cell);
                let given = self.into_temp(RValue::Binary(BinOp::Ne, fields.clone(), Operand::Const(Const::Undef)), Ty::Bool, Repr::Int);
                let (found, next) = (self.fresh(), self.fresh());
                self.terminate(Term::If { cond: given, then: found, else_: next });
                self.start(found);
                let (rv, _, _) = self.convert(RValue::Use(fields), crate::infer::rest_ty(), Repr::F64, &record, Repr::F64);
                self.emit(StmtKind::Assign(Place::Local(out), rv));
                self.terminate(Term::Goto(done));
                self.start(next);
                let refuse = self.rt_call("ts_unknown_opaque", vec![], Ty::Void, Repr::Int);
                self.emit(StmtKind::Eval(refuse));
                self.terminate(Term::Unreachable);
            } else if let Ty::Array(elem) = &m {
                let elem = (**elem).clone();
                let rv = self.sum_get(of, &m, o.clone());
                let list = self.into_temp(rv, m.clone(), Repr::F64);
                let rv = self.dict_new(&Ty::Unknown, record.clone());
                let filled = self.into_temp(rv, record.clone(), Repr::F64);
                let base = list.local().expect("a temporary is a local");
                self.each_index(&list, |b, index| {
                    let key = b.rt_call("ts_int_to_str", vec![index.clone()], Ty::Str, Repr::F64);
                    let key = b.into_temp(key, Ty::Str, Repr::F64);
                    let load = RValue::Load(Place::Index { base, index: Box::new(index) });
                    let value = b.into_temp(load, elem.clone(), Repr::F64);
                    b.dict_set(filled.clone(), key, value);
                    Ok(())
                })?;
                self.emit(StmtKind::Assign(Place::Local(out), RValue::Use(filled)));
                self.terminate(Term::Goto(done));
            } else {
                let rv = self.sum_get(of, &m, o.clone());
                let (rv, _, _) = self.convert(rv, m.clone(), Repr::F64, &record, Repr::F64);
                self.emit(StmtKind::Assign(Place::Local(out), rv));
                self.terminate(Term::Goto(done));
            }
        }
        self.start(default);
        let _ = span;
        let refuse = self.rt_call("ts_unknown_opaque", vec![], Ty::Void, Repr::Int);
        self.emit(StmtKind::Eval(refuse));
        self.terminate(Term::Unreachable);
        self.start(done);
        Ok(Operand::Copy(Place::Local(out)))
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
/// `Object.fromEntries`, which answers a record, or an `any` holding one
/// where nothing says what the pairs are of: `api::object::from_entries_ty`.
pub fn from_entries<'a>(b: &mut Builder<'a>, mut cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    if !matches!(cx.ty.inner(), Ty::Unknown) {
        return from_entries_record(b, cx);
    }
    let answered = std::mem::replace(&mut cx.ty, Ty::Dict(Arc::new(Ty::Unknown)));
    let (rv, t, r) = from_entries_record(b, cx)?;
    Ok(b.convert(rv, t, r, &answered, Repr::F64))
}

fn from_entries_record<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let Some(e) = cx.call.arguments.first().and_then(|a| a.as_expression()) else {
        return err(b.file, cx.span, "`Object.fromEntries` needs an array of pairs");
    };
    let Ty::Dict(vty) = cx.ty.inner().clone() else {
        return err(b.file, cx.span, "`Object.fromEntries` should answer a record");
    };
    let vty = Arc::unwrap_or_clone(vty);
    let (rv, at, ar) = b.expr(e)?;
    // A `Map<string, V>` is the same runtime object a `Dict` is, so this is
    // the table's own shape copied with a reference taken on every key and
    // value rather than a walk that reinserts each.
    //
    // Not where the type says nothing of the keys or the values: that is a
    // table narrowed out of an `unknown`, which holds whatever it holds, so
    // its entries are walked, each boxed by what the table says, the key
    // taking its string form as any key of an object does.
    if let Ty::Map(k, v) = at.inner().clone() {
        let any = |t: &Ty| matches!(t.inner(), Ty::Unknown | Ty::Any);
        let m = b.materialise(rv, at.clone(), ar);
        if !any(&k) && !any(&v) {
            let out = b.rt_call("ts_dict_from_map", vec![m], cx.ty.clone(), Repr::F64);
            return Ok((out, cx.ty.clone(), Repr::F64));
        }
        let pair = Ty::tuple(vec![(*k).clone(), (*v).clone()]);
        let Some(&ti) = b.a.tuple_shape.get(&[(*k).clone(), (*v).clone()][..]) else {
            return err(b.file, cx.span, "this pair has no layout");
        };
        let entries = b.map_entries(m, &k, &v, cx.span)?;
        let pairs = b.into_temp(entries, Ty::Array(Arc::new(pair.clone())), Repr::F64);
        let Some(base) = pairs.local() else {
            return err(b.file, cx.span, "an `Object.fromEntries` argument has to be in a local");
        };
        let rv = b.dict_new(&vty, cx.ty.clone());
        let d = b.into_temp(rv, cx.ty.clone(), Repr::F64);
        b.each_index(&pairs, |b, index| {
            let item = b.into_temp(RValue::Load(Place::Index { base, index: Box::new(index) }), pair.clone(), Repr::F64);
            let Some(pbase) = item.local() else { return err(b.file, cx.span, "a pair has to be in a local") };
            let name = b.into_temp(RValue::Load(Place::Field { base: pbase, index: 0, owner: FieldOwner::Tuple(ti) }), (*k).clone(), Repr::F64);
            let key = b.to_string_op(name, &k, Repr::F64, cx.span)?;
            let load = RValue::Load(Place::Field { base: pbase, index: 1, owner: FieldOwner::Tuple(ti) });
            let (rv, t, r) = b.convert(load, (*v).clone(), Repr::F64, &vty, Repr::F64);
            let value = b.materialise(rv, t, r);
            b.dict_set(d.clone(), key, value);
            Ok(())
        })?;
        return Ok((RValue::Use(d), cx.ty, Repr::F64));
    }
    // Any other iterable of pairs is the array `[...e]` would build.
    let (rv, at, ar) = if matches!(at.inner(), Ty::Array(_)) { (rv, at, ar) } else { b.value_as_array(rv, at, ar, cx.span)? };
    let Ty::Array(pair) = at.inner().clone() else {
        return err(b.file, cx.span, format!("`Object.fromEntries` needs an array of pairs, got `{at}`"));
    };
    if let Ty::Array(both) = pair.inner().clone() {
        let pairs = b.materialise(rv, at, ar);
        let Some(base) = pairs.local() else {
            return err(b.file, cx.span, "an `Object.fromEntries` argument has to be in a local");
        };
        let rv = b.dict_new(&vty, cx.ty.clone());
        let d = b.into_temp(rv, cx.ty.clone(), Repr::F64);
        let held = Ty::Array(Arc::clone(&both));
        let er = b.elem_r(&both);
        b.each_index(&pairs, |b, index| {
            let item = b.into_temp(RValue::Load(Place::Index { base, index: Box::new(index) }), held.clone(), Repr::F64);
            let Some(pbase) = item.local() else { return err(b.file, cx.span, "a pair has to be in a local") };
            let name = b.into_temp(RValue::Load(Place::Index { base: pbase, index: Box::new(Operand::Const(Const::Int(0))) }), (*both).clone(), er);
            let key = b.to_string_op(name, &both, er, cx.span)?;
            let load = RValue::Load(Place::Index { base: pbase, index: Box::new(Operand::Const(Const::Int(1))) });
            let (rv, t, r) = b.convert(load, (*both).clone(), er, &vty, Repr::F64);
            let value = b.materialise(rv, t, r);
            b.dict_set(d.clone(), key, value);
            Ok(())
        })?;
        return Ok((RValue::Use(d), cx.ty, Repr::F64));
    }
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
    b.dict_set(d.clone(), key, value);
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

/// `Map.groupBy(items, callback)` (ES2024).
pub fn map_group_by<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    group_by(b, cx, true)
}

/// `Object.groupBy(items, callback)` (ES2024), returning a null-prototype
/// record (`[Object: null prototype] { ... }`).
pub fn object_group_by<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    group_by(b, cx, false)
}

fn group_by<'a>(b: &mut Builder<'a>, cx: Cx<'a>, is_map: bool) -> R<(RValue, Ty, Repr)> {
    let what = if is_map { "`Map.groupBy`" } else { "`Object.groupBy`" };
    let Some(iter_arg) = cx.call.arguments.first().and_then(|a| a.as_expression()) else {
        return err(b.file, cx.span, format!("{what} needs an iterable"));
    };
    let Some(cb_arg) = cx.call.arguments.get(1).and_then(|a| a.as_expression()) else {
        return err(b.file, cx.span, format!("{what} needs a callback"));
    };
    let (irv, it, ir) = b.expr(iter_arg)?;
    let (arv, at, ar) = if matches!(it.inner(), Ty::Array(_)) {
        (irv, it, ir)
    } else {
        b.value_as_array(irv, it, ir, cx.span)?
    };
    let Ty::Array(src_elem) = at.inner().clone() else {
        return err(b.file, cx.span, format!("{what} needs an iterable, got `{at}`"));
    };
    let items_arr = b.materialise(arv, at, ar);
    let Some(arr_base) = items_arr.local() else {
        return err(b.file, cx.span, format!("{what} iterable must be in a local"));
    };

    let (crv, ct, cr) = b.expr(cb_arg)?;
    let Ty::Fn(fn_ty) = ct.inner().clone() else {
        return err(b.file, cx.span, format!("{what} callback must be a function"));
    };
    let cb = b.materialise(crv, ct, cr);

    let (k_ty, bucket_ty, elem_ty) = if is_map {
        let Ty::Map(k, v) = cx.ty.inner().clone() else {
            return err(b.file, cx.span, "`Map.groupBy` should answer a `Map`");
        };
        let Ty::Array(e) = v.inner().clone() else {
            return err(b.file, cx.span, "`Map.groupBy` values must be arrays");
        };
        (Arc::unwrap_or_clone(k), Arc::unwrap_or_clone(v), Arc::unwrap_or_clone(e))
    } else {
        let Ty::Dict(v) = cx.ty.inner().clone() else {
            return err(b.file, cx.span, "`Object.groupBy` should answer a record");
        };
        let Ty::Array(e) = v.inner().clone() else {
            return err(b.file, cx.span, "`Object.groupBy` values must be arrays");
        };
        (Ty::Str, Arc::unwrap_or_clone(v), Arc::unwrap_or_clone(e))
    };

    let out = if is_map {
        let kind = super::collection::key_kind(&k_ty);
        let kops = if kind == 2 {
            b.runtime_array(&k_ty, "a map's keys", cx.span)?;
            elem_ops_operand(&k_ty)
        } else if k_ty.is_bool() {
            elem_ops_operand(&k_ty)
        } else {
            Operand::Const(Const::Undef)
        };
        let rv = b.rt_call(
            "ts_map_new",
            vec![Operand::Const(Const::Int(kind)), kops, elem_ops_operand(&bucket_ty)],
            cx.ty.clone(),
            Repr::F64,
        );
        b.into_temp(rv, cx.ty.clone(), Repr::F64)
    } else {
        let rv = b.dict_new(&bucket_ty, cx.ty.clone());
        let d = b.into_temp(rv, cx.ty.clone(), Repr::F64);
        let mark = b.rt_call("ts_map_set_null_proto", vec![d.clone()], Ty::Void, Repr::Int);
        b.emit(StmtKind::Eval(mark));
        d
    };

    let src_er = b.elem_r(&src_elem);
    let elem_er = b.elem_r(&elem_ty);
    b.each_index(&items_arr, |b, index| {
        let raw_item = b.into_temp(
            RValue::Load(Place::Index { base: arr_base, index: Box::new(index.clone()) }),
            (*src_elem).clone(),
            src_er,
        );
        let mut call_args = Vec::new();
        let mut passed = 0usize;
        if let Some(p0) = fn_ty.params.first() {
            let (rv, t, r) = b.convert(RValue::Use(raw_item.clone()), (*src_elem).clone(), src_er, p0, Repr::F64);
            call_args.push(b.materialise(rv, t, r));
            passed = 1;
        }
        if let Some(p1) = fn_ty.params.get(1) {
            let (rv, t, r) = b.convert(RValue::Use(index), Ty::Num, Repr::Int, p1, Repr::F64);
            call_args.push(b.materialise(rv, t, r));
            passed = 2;
        }
        b.pad_closure_args(&mut call_args, &fn_ty.params);
        if fn_ty.this_param.is_some() {
            call_args.insert(0, Operand::Const(Const::Undef));
        }
        let key_rv = b.closure_call(
            Callee::Closure(cb.clone()),
            call_args,
            passed,
            fn_ty.ret.clone(),
            Repr::F64,
        );
        let raw_key = b.into_temp(key_rv, fn_ty.ret.clone(), Repr::F64);
        let hashed = if is_map {
            let (krv, kt, kr) = b.convert(RValue::Use(raw_key), fn_ty.ret.clone(), Repr::F64, &k_ty, Repr::F64);
            let k_op = b.materialise(krv, kt, kr);
            b.map_key(k_op, &k_ty)
        } else {
            let k_str = b.to_string_op(raw_key, &fn_ty.ret, Repr::F64, cx.span)?;
            super::collection::MapKey::Str(k_str)
        };

        let (item_rv, item_t, item_r) = b.convert(
            RValue::Use(raw_item),
            (*src_elem).clone(),
            src_er,
            &elem_ty,
            elem_er,
        );
        let item_val = b.materialise(item_rv, item_t, item_r);

        let slot = b.slot_temp(bucket_ty.clone(), Repr::F64, &out);
        let lookup = b.map_slot_call(out.clone(), hashed.clone(), Ty::Num, Repr::Int);
        b.emit(StmtKind::Assign(Place::Local(slot), lookup));
        let found = b.into_temp(
            RValue::Binary(BinOp::Ne, Operand::Copy(Place::Local(slot)), Operand::Const(Const::Undef)),
            Ty::Bool,
            Repr::Int,
        );
        let (hit, miss, join) = (b.fresh(), b.fresh(), b.fresh());
        b.terminate(Term::If { cond: found, then: hit, else_: miss });

        b.start(hit);
        let bucket = b.into_temp(RValue::Load(Place::Cell(slot)), bucket_ty.clone(), Repr::F64);
        let push_slot = b.slot_temp(elem_ty.clone(), elem_er, &bucket);
        let push = b.rt_call("ts_array_push_slot", vec![bucket], elem_ty.clone(), elem_er);
        b.emit(StmtKind::Assign(Place::Local(push_slot), push));
        b.emit(StmtKind::Assign(Place::Cell(push_slot), RValue::Use(item_val.clone())));
        b.terminate(Term::Goto(join));

        b.start(miss);
        let fresh_arr = b.into_temp(
            RValue::Array {
                elem: elem_ty.clone(),
                elem_repr: elem_er,
                items: vec![item_val],
                on_stack: false,
            },
            bucket_ty.clone(),
            Repr::F64,
        );
        b.map_store(out.clone(), hashed, Some(fresh_arr));
        b.terminate(Term::Goto(join));

        b.start(join);
        Ok(())
    })?;
    Ok((RValue::Use(out), cx.ty, Repr::F64))
}

/// `Object.prototype.hasOwnProperty` held as a value (`has.call(obj, key)`).
pub fn proto_has_own_value<'a>(
    b: &mut Builder<'a>,
    values: &[(Operand, Ty, Repr)],
    span: Span,
) -> R<(RValue, Ty, Repr)> {
    let Some((recv, _, _)) = values.first() else {
        return err(b.file, span, "`hasOwnProperty` needs a receiver");
    };
    let Some((key, _, _)) = values.get(1) else {
        return err(b.file, span, "`hasOwnProperty` takes a property name");
    };
    let rv = b.object_has_property(recv.clone(), &Ty::Unknown, key.clone(), false)?;
    Ok((rv, Ty::Bool, Repr::Int))
}

/// `Object.prototype.propertyIsEnumerable` held as a value.
pub fn proto_prop_enumerable_value<'a>(
    b: &mut Builder<'a>,
    values: &[(Operand, Ty, Repr)],
    span: Span,
) -> R<(RValue, Ty, Repr)> {
    let Some((recv, _, _)) = values.first() else {
        return err(b.file, span, "`propertyIsEnumerable` needs a receiver");
    };
    let Some((key, _, _)) = values.get(1) else {
        return err(b.file, span, "`propertyIsEnumerable` takes a property name");
    };
    let tag = b.into_temp(RValue::SumTag(recv.clone()), Ty::Num, Repr::Int);
    let out = b.temp(Ty::Bool, Repr::Int);
    let join = b.fresh();
    let slots = b.a.tagged_slots(&Ty::Unknown).expect("unknown slots");
    for (member, _, slot_tag) in slots {
        let cond = b.into_temp(
            RValue::Binary(BinOp::Eq, tag.clone(), Operand::Const(Const::Int(i64::from(slot_tag)))),
            Ty::Bool,
            Repr::Int,
        );
        let (hit, next) = (b.fresh(), b.fresh());
        b.terminate(Term::If { cond, then: hit, else_: next });
        b.start(hit);
        if crate::ty::has_own_length(&member) {
            let len_key = Operand::Const(Const::Str(b.intern("length")));
            let is_len = b.into_temp(RValue::Binary(BinOp::Eq, key.clone(), len_key), Ty::Bool, Repr::Int);
            let not_len = b.into_temp(RValue::Unary(UnOp::Not, is_len), Ty::Bool, Repr::Int);
            let inner = b.tagged_member_read(&Ty::Unknown, &member, recv.clone(), Repr::F64);
            let own = b.object_has_property(inner, &member, key.clone(), false)?;
            let own = b.into_temp(own, Ty::Bool, Repr::Int);
            b.emit(StmtKind::Assign(Place::Local(out), RValue::Binary(BinOp::BitAnd, not_len, own)));
        } else if member == Ty::Described {
            let own = b.described_has_property(recv, &Ty::Unknown, key.clone(), false)?;
            b.emit(StmtKind::Assign(Place::Local(out), own));
        } else {
            let inner = b.tagged_member_read(&Ty::Unknown, &member, recv.clone(), Repr::F64);
            let own = b.object_has_property(inner, &member, key.clone(), false)?;
            b.emit(StmtKind::Assign(Place::Local(out), own));
        }
        b.terminate(Term::Goto(join));
        b.start(next);
    }
    b.terminate(Term::Unreachable);
    b.start(join);
    Ok((RValue::Use(Operand::Copy(Place::Local(out))), Ty::Bool, Repr::Int))
}

fn object_to_string_tag(ty: &Ty) -> String {
    match ty.inner() {
        Ty::Undef | Ty::Void => "[object Undefined]".into(),
        Ty::Null => "[object Null]".into(),
        Ty::Bool => "[object Boolean]".into(),
        Ty::Num => "[object Number]".into(),
        Ty::Str | Ty::StrLit(_) | Ty::StrSet(_) => "[object String]".into(),
        Ty::Array(_) | Ty::Tuple(_) => "[object Array]".into(),
        Ty::Fn(_) => "[object Function]".into(),
        Ty::Regex | Ty::RegExp => "[object RegExp]".into(),
        Ty::Date => "[object Date]".into(),
        Ty::Map(..) => "[object Map]".into(),
        Ty::Set(_) => "[object Set]".into(),
        Ty::Promise(_) => "[object Promise]".into(),
        Ty::ArrayBuffer => "[object ArrayBuffer]".into(),
        Ty::SharedArrayBuffer => "[object SharedArrayBuffer]".into(),
        Ty::DataView => "[object DataView]".into(),
        Ty::TypedArray(p) => format!(
            "[object {}]",
            if *p == crate::ty::Prim::U8B { "Uint8Array" } else { p.name() }
        ),
        Ty::Headers => "[object Headers]".into(),
        Ty::Request => "[object Request]".into(),
        Ty::Response => "[object Response]".into(),
        Ty::Blob => "[object Blob]".into(),
        Ty::File => "[object File]".into(),
        Ty::FormData(_) => "[object FormData]".into(),
        Ty::SearchParams => "[object URLSearchParams]".into(),
        Ty::Controller => "[object AbortController]".into(),
        Ty::Signal => "[object AbortSignal]".into(),
        Ty::ReadableStream(_) => "[object ReadableStream]".into(),
        Ty::WritableStream(_) => "[object WritableStream]".into(),
        Ty::TransformStream(_, _) => "[object TransformStream]".into(),
        Ty::TextEncoder => "[object TextEncoder]".into(),
        Ty::TextDecoder => "[object TextDecoder]".into(),
        Ty::Gen(..) => "[object Generator]".into(),
        Ty::AsyncGen(_) => "[object AsyncGenerator]".into(),
        Ty::Arguments => "[object Arguments]".into(),
        Ty::Class(c) if c == "Error" || c.ends_with("Error") => "[object Error]".into(),
        _ => "[object Object]".into(),
    }
}

/// `Object.prototype.toString` held as a value (`Object.prototype.toString.call(x)`).
pub fn proto_to_string_value<'a>(
    b: &mut Builder<'a>,
    values: &[(Operand, Ty, Repr)],
    span: Span,
) -> R<(RValue, Ty, Repr)> {
    let Some((recv, _, _)) = values.first() else {
        return err(b.file, span, "`toString` needs a receiver");
    };
    let name = b.obj_to_string_helper();
    let call = b.user_call(name, vec![recv.clone()], Ty::Str, Repr::F64);
    Ok((call, Ty::Str, Repr::F64))
}

/// `obj.hasOwnProperty(key)` (`Object.prototype.hasOwnProperty`).
pub fn proto_has_own<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let recv = cx.receiver(b)?;
    let Some(ke) = cx.call.arguments.first().and_then(|a| a.as_expression()) else {
        return err(b.file, cx.span, "`hasOwnProperty` takes a property name");
    };
    let (krv, kt, kr) = b.expr_as(ke, &Ty::Str, Repr::F64)?;
    let key = b.materialise(krv, kt, kr);
    let rv = b.object_has_property(recv, &cx.recv_ty, key, false)?;
    Ok((rv, Ty::Bool, Repr::Int))
}

/// `obj.propertyIsEnumerable(key)` (`Object.prototype.propertyIsEnumerable`).
pub fn proto_prop_enumerable<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let recv = cx.receiver(b)?;
    let Some(ke) = cx.call.arguments.first().and_then(|a| a.as_expression()) else {
        return err(b.file, cx.span, "`propertyIsEnumerable` takes a property name");
    };
    let (krv, kt, kr) = b.expr_as(ke, &Ty::Str, Repr::F64)?;
    let key = b.materialise(krv, kt, kr);
    let inner = cx.recv_ty.inner().clone();
    // Arrays, strings, tuples, typed arrays: `"length"` is own but non-enumerable.
    if crate::ty::has_own_length(&inner) {
        let len_key = Operand::Const(Const::Str(b.intern("length")));
        let is_len = b.into_temp(
            RValue::Binary(BinOp::Eq, key.clone(), len_key),
            Ty::Bool,
            Repr::Int,
        );
        let not_len = b.into_temp(RValue::Unary(UnOp::Not, is_len), Ty::Bool, Repr::Int);
        let own = b.object_has_property(recv, &cx.recv_ty, key, false)?;
        let own = b.into_temp(own, Ty::Bool, Repr::Int);
        return Ok((RValue::Binary(BinOp::BitAnd, not_len, own), Ty::Bool, Repr::Int));
    }
    // Classes with non-enumerable (`hidden`) fields (e.g. `Error.message`).
    if let Ty::Class(ref cname) = inner
        && let Some(ci) = b.a.classes.get(cname)
        && !ci.hidden.is_empty()
    {
        let mut hidden_names: Vec<String> = ci.hidden.iter().cloned().collect();
        hidden_names.sort();
        let own = b.object_has_property(recv, &cx.recv_ty, key.clone(), false)?;
        let mut ok = b.into_temp(own, Ty::Bool, Repr::Int);
        for h in hidden_names {
            let h_op = Operand::Const(Const::Str(b.intern(&h)));
            let ne = b.into_temp(RValue::Binary(BinOp::Ne, key.clone(), h_op), Ty::Bool, Repr::Int);
            ok = b.into_temp(RValue::Binary(BinOp::BitAnd, ok, ne), Ty::Bool, Repr::Int);
        }
        return Ok((RValue::Use(ok), Ty::Bool, Repr::Int));
    }
    let rv = b.object_has_property(recv, &cx.recv_ty, key, false)?;
    Ok((rv, Ty::Bool, Repr::Int))
}

/// `obj.toString()` (`Object.prototype.toString`).
pub fn proto_to_string<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let _recv = cx.receiver(b)?;
    let tag = match cx.recv_ty.inner() {
        Ty::Map(..) => "[object Map]",
        Ty::Set(_) => "[object Set]",
        Ty::Promise(_) => "[object Promise]",
        Ty::ArrayBuffer => "[object ArrayBuffer]",
        Ty::SharedArrayBuffer => "[object SharedArrayBuffer]",
        Ty::DataView => "[object DataView]",
        Ty::Headers => "[object Headers]",
        Ty::Request => "[object Request]",
        Ty::Response => "[object Response]",
        Ty::Blob => "[object Blob]",
        Ty::File => "[object File]",
        Ty::FormData(_) => "[object FormData]",
        Ty::SearchParams => "[object URLSearchParams]",
        Ty::Controller => "[object AbortController]",
        Ty::Signal => "[object AbortSignal]",
        Ty::ReadableStream(_) => "[object ReadableStream]",
        Ty::WritableStream(_) => "[object WritableStream]",
        Ty::TransformStream(_, _) => "[object TransformStream]",
        Ty::TextEncoder => "[object TextEncoder]",
        Ty::TextDecoder => "[object TextDecoder]",
        Ty::Gen(..) => "[object Generator]",
        Ty::AsyncGen(_) => "[object AsyncGenerator]",
        Ty::Arguments => "[object Arguments]",
        _ => "[object Object]",
    };
    let s = b.intern(tag);
    Ok((RValue::Use(Operand::Const(Const::Str(s))), Ty::Str, Repr::F64))
}

/// `obj.valueOf()` (`Object.prototype.valueOf`): returns `this`.
pub fn proto_value_of<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let recv = cx.receiver(b)?;
    Ok(b.convert(RValue::Use(recv), cx.recv_ty, cx.recv_repr, &cx.ty, cx.repr))
}

/// `Object.prototype.constructor` held as a value: canonical static `Object`
/// constructor closure (`name = "Object"`, `length = 1`).
pub fn object_ctor_value<'a>(
    b: &mut Builder<'a>,
    values: &[(Operand, Ty, Repr)],
    _span: Span,
) -> R<(RValue, Ty, Repr)> {
    let sym = b.body.name.clone();
    b.record_fn_meta(&sym, "Object", 1, crate::build::FnKind::Plain, None);
    let dict_ty = Ty::Dict(Arc::new(Ty::Unknown));
    let Some((arg, at, ar)) = values.get(1) else {
        let made = b.dict_new(&Ty::Unknown, dict_ty.clone());
        let made = b.into_temp(made, dict_ty.clone(), Repr::F64);
        return Ok(b.convert(RValue::Use(made), dict_ty, Repr::F64, &Ty::Any, Repr::F64));
    };
    let out = b.temp(Ty::Any, Repr::F64);
    let nullish = b.is_nullish(arg.clone(), at);
    let (make_empty, keep, join) = (b.fresh(), b.fresh(), b.fresh());
    b.terminate(Term::If { cond: nullish, then: make_empty, else_: keep });
    b.start(make_empty);
    let made = b.dict_new(&Ty::Unknown, dict_ty.clone());
    let made = b.into_temp(made, dict_ty.clone(), Repr::F64);
    let (rv, _, _) = b.convert(RValue::Use(made), dict_ty, Repr::F64, &Ty::Any, Repr::F64);
    b.emit(StmtKind::Assign(Place::Local(out), rv));
    b.terminate(Term::Goto(join));
    b.start(keep);
    let (rv, _, _) = b.convert(RValue::Use(arg.clone()), at.clone(), *ar, &Ty::Any, Repr::F64);
    b.emit(StmtKind::Assign(Place::Local(out), rv));
    b.terminate(Term::Goto(join));
    b.start(join);
    Ok((RValue::Use(Operand::Copy(Place::Local(out))), Ty::Any, Repr::F64))
}

/// Direct call lowering for `Object.prototype.constructor(...)`.
pub fn proto_constructor<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let dict_ty = Ty::Dict(Arc::new(Ty::Unknown));
    let Some(arg_expr) = cx.call.arguments.first().and_then(|a| a.as_expression()) else {
        let made = b.dict_new(&Ty::Unknown, dict_ty.clone());
        let made = b.into_temp(made, dict_ty.clone(), Repr::F64);
        return Ok(b.convert(RValue::Use(made), dict_ty, Repr::F64, &cx.ty, cx.repr));
    };
    let (rv, at, ar) = b.expr(arg_expr)?;
    let arg = b.materialise(rv, at.clone(), ar);
    if matches!(at.inner(), Ty::Null | Ty::Undef | Ty::Void) {
        let made = b.dict_new(&Ty::Unknown, dict_ty.clone());
        let made = b.into_temp(made, dict_ty.clone(), Repr::F64);
        return Ok(b.convert(RValue::Use(made), dict_ty, Repr::F64, &cx.ty, cx.repr));
    }
    Ok(b.convert(RValue::Use(arg), at, ar, &cx.ty, cx.repr))
}

/// `Number.prototype.valueOf` held as a value (`Number.prototype.valueOf.call(x)`).
/// Returns the primitive number if `this` is a number, otherwise throws `TypeError`.
pub fn number_value_of_value<'a>(
    b: &mut Builder<'a>,
    values: &[(Operand, Ty, Repr)],
    span: Span,
) -> R<(RValue, Ty, Repr)> {
    let Some((recv, _, _)) = values.first() else {
        return err(b.file, span, "`Number.prototype.valueOf` needs a receiver");
    };
    let out = b.temp(Ty::Num, Repr::F64);
    let (bad, check, join) = (b.fresh(), b.fresh(), b.fresh());
    let is_nullish = b.is_nullish(recv.clone(), &Ty::Unknown);
    b.terminate(Term::If { cond: is_nullish, then: bad, else_: check });
    b.start(check);
    if let Some((_, num_tag)) = b.a.slot_of(&Ty::Unknown, &Ty::Num) {
        let tag = b.into_temp(RValue::SumTag(recv.clone()), Ty::Num, Repr::Int);
        let is_num = b.into_temp(
            RValue::Binary(BinOp::Eq, tag, Operand::Const(Const::Int(i64::from(num_tag)))),
            Ty::Bool,
            Repr::Int,
        );
        let hit = b.fresh();
        b.terminate(Term::If { cond: is_num, then: hit, else_: bad });
        b.start(hit);
        let val = b.sum_get(&Ty::Unknown, &Ty::Num, recv.clone());
        b.emit(StmtKind::Assign(Place::Local(out), val));
        b.terminate(Term::Goto(join));
    } else {
        b.terminate(Term::Goto(bad));
    }
    b.start(bad);
    let msg = Operand::Const(Const::Str(b.intern("Number.prototype.valueOf requires that 'this' be a Number")));
    let throws = b.rt_call("ts_type_error", vec![msg], Ty::Void, Repr::Int);
    b.emit(StmtKind::Eval(throws));
    b.terminate(Term::Unreachable);
    b.start(join);
    Ok((RValue::Use(Operand::Copy(Place::Local(out))), Ty::Num, Repr::F64))
}

/// `Boolean.prototype.valueOf` held as a value (`Boolean.prototype.valueOf.call(x)`).
/// Returns the primitive boolean if `this` is a boolean, otherwise throws `TypeError`.
pub fn boolean_value_of_value<'a>(
    b: &mut Builder<'a>,
    values: &[(Operand, Ty, Repr)],
    span: Span,
) -> R<(RValue, Ty, Repr)> {
    let Some((recv, _, _)) = values.first() else {
        return err(b.file, span, "`Boolean.prototype.valueOf` needs a receiver");
    };
    let out = b.temp(Ty::Bool, Repr::Int);
    let (bad, check, join) = (b.fresh(), b.fresh(), b.fresh());
    let is_nullish = b.is_nullish(recv.clone(), &Ty::Unknown);
    b.terminate(Term::If { cond: is_nullish, then: bad, else_: check });
    b.start(check);
    if let Some((_, bool_tag)) = b.a.slot_of(&Ty::Unknown, &Ty::Bool) {
        let tag = b.into_temp(RValue::SumTag(recv.clone()), Ty::Num, Repr::Int);
        let is_bool = b.into_temp(
            RValue::Binary(BinOp::Eq, tag, Operand::Const(Const::Int(i64::from(bool_tag)))),
            Ty::Bool,
            Repr::Int,
        );
        let hit = b.fresh();
        b.terminate(Term::If { cond: is_bool, then: hit, else_: bad });
        b.start(hit);
        let val = b.sum_get(&Ty::Unknown, &Ty::Bool, recv.clone());
        b.emit(StmtKind::Assign(Place::Local(out), val));
        b.terminate(Term::Goto(join));
    } else {
        b.terminate(Term::Goto(bad));
    }
    b.start(bad);
    let msg = Operand::Const(Const::Str(b.intern("Boolean.prototype.valueOf requires that 'this' be a Boolean")));
    let throws = b.rt_call("ts_type_error", vec![msg], Ty::Void, Repr::Int);
    b.emit(StmtKind::Eval(throws));
    b.terminate(Term::Unreachable);
    b.start(join);
    Ok((RValue::Use(Operand::Copy(Place::Local(out))), Ty::Bool, Repr::Int))
}

/// `async_hooks.AsyncResource` as a constructable value.
pub fn async_resource_ctor<'a>(
    b: &mut Builder<'a>,
    _recv: Option<(Operand, Ty)>,
    _span: Span,
) -> R<(RValue, Ty, Repr)> {
    let mut sig = crate::ty::FnTy::with_rest(
        vec![Ty::Str, Ty::Unknown],
        Ty::AsyncResource,
        1,
        false,
    );
    sig.construct = true;
    let symbol = "ts.api.async_hooks.AsyncResource.ctor".to_string();
    if b.lifted.insert(symbol.clone()) {
        let saved = b.swap_out();
        let saved_unwind_entry = std::mem::take(&mut b.unwind_entry);
        b.body = Body::new(symbol.clone(), (Ty::AsyncResource, Repr::F64));
        let env_shape = match b.envs.iter().position(|s| s.is_empty()) {
            Some(i) => i as u32,
            None => {
                b.envs.push(Vec::new());
                (b.envs.len() - 1) as u32
            }
        };
        b.body.env_shape = Some(env_shape);
        let env = b.body.new_local(Ty::Undef, Repr::F64, None);
        let name_l = b.body.new_local(Ty::Str, Repr::F64, None);
        let opts_l = b.body.new_local(Ty::Unknown, Repr::F64, None);
        b.body.params.extend([env, name_l, opts_l]);
        b.reserve_argc(true);
        let entry = b.fresh();
        b.start_entry(entry);
        let rv = b.rt_call("ts_async_resource_new", vec![], Ty::AsyncResource, Repr::F64);
        let res = b.into_temp(rv, Ty::AsyncResource, Repr::F64);
        b.terminate(Term::Return(Some(res)));
        let body = std::mem::replace(&mut b.body, Body::new(String::new(), (Ty::Void, Repr::Int)));
        b.unwind_entry = saved_unwind_entry;
        b.swap_in(saved);
        b.extra.push(body);
        b.record_fn_meta(&symbol, "AsyncResource", 1, crate::build::FnKind::Class, None);
    }
    let value = b.static_closure(symbol, crate::ty::FunctionKind::Ordinary);
    Ok((value, Ty::Fn(Arc::new(sig)), Repr::F64))
}

/// `Object.getOwnPropertySymbols(obj)`.
pub fn get_own_property_symbols<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let Some(arg) = cx.call.arguments.first().and_then(|a| a.as_expression()) else {
        return err(b.file, cx.span, "`Object.getOwnPropertySymbols` needs an argument");
    };
    let (rv, at, ar) = b.expr(arg)?;
    let o = b.materialise(rv, at.clone(), ar);
    let sym_arr = Ty::Array(Arc::new(Ty::Symbol));
    let out = b.own_symbols(&o, &at, cx.span)?;
    Ok(b.convert(out, sym_arr, Repr::F64, &cx.ty, cx.repr))
}

/// `Object.getPrototypeOf(x)`.
pub fn get_prototype_of<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let Some(arg) = cx.call.arguments.first().and_then(|a| a.as_expression()) else {
        return err(b.file, cx.span, "`Object.getPrototypeOf` needs an argument");
    };
    let (rv, at, ar) = b.expr(arg)?;
    let o = b.materialise(rv, at.clone(), ar);
    if at.is_opt() && !matches!(at.inner(), Ty::Unknown | Ty::Any | Ty::Null | Ty::Undef | Ty::Void) {
        let nullish = b.is_nullish(o.clone(), &at);
        let (bad, ok) = (b.fresh(), b.fresh());
        b.terminate(Term::If { cond: nullish, then: bad, else_: ok });
        b.start(bad);
        let throws = b.rt_call("ts_keys_of_nothing", vec![], Ty::Array(Arc::new(Ty::Str)), Repr::F64);
        b.emit(StmtKind::Eval(throws));
        b.terminate(Term::Unreachable);
        b.start(ok);
        let inner = at.inner().clone();
        let (rv, t, r) = b.convert(RValue::Use(o), at, ar, &inner, Repr::F64);
        let unwrapped = b.materialise(rv, t.clone(), r);
        let (res, rt, rr) = b.proto_of_value(unwrapped, &t, r, cx.span)?;
        return Ok(b.convert(res, rt, rr, &cx.ty, cx.repr));
    }
    let (res, rt, rr) = b.proto_of_value(o, &at, ar, cx.span)?;
    Ok(b.convert(res, rt, rr, &cx.ty, cx.repr))
}

impl<'a> Builder<'a> {
    fn symbol_operand_for_key(&mut self, name: &str) -> Option<Operand> {
        let wk: Option<i64> = match name {
            "@@asyncIterator" => Some(0),
            "@@hasInstance" => Some(1),
            "@@isConcatSpreadable" => Some(2),
            "@@iterator" => Some(3),
            "@@match" => Some(4),
            "@@matchAll" => Some(5),
            "@@replace" => Some(6),
            "@@search" => Some(7),
            "@@species" => Some(8),
            "@@split" => Some(9),
            "@@toPrimitive" => Some(10),
            "@@toStringTag" => Some(11),
            "@@unscopables" => Some(12),
            "@@dispose" => Some(13),
            "@@asyncDispose" => Some(14),
            _ => None,
        };
        if let Some(idx) = wk {
            let rv = self.rt_call("ts_symbol_well_known", vec![Operand::Const(Const::Int(idx))], Ty::Symbol, Repr::F64);
            return Some(self.into_temp(rv, Ty::Symbol, Repr::F64));
        }
        if let Some(desc) = name.strip_prefix("@@sym:") {
            let s = Operand::Const(Const::Str(self.intern(desc)));
            let rv = self.rt_call("ts_symbol_for", vec![s], Ty::Symbol, Repr::F64);
            return Some(self.into_temp(rv, Ty::Symbol, Repr::F64));
        }
        if name.starts_with("@@unique:") {
            if let Some((g, gty, gr)) = self
                .globals
                .values()
                .find(|(_, t, _)| matches!(t.inner(), Ty::UniqueSym(u) if u == name))
                .cloned()
            {
                let (rv, t, r) = self.convert(RValue::Load(Place::Global(g)), gty, gr, &Ty::Symbol, Repr::F64);
                return Some(self.materialise(rv, t, r));
            }
            let s = Operand::Const(Const::Str(self.intern(name)));
            let rv = self.rt_call("ts_symbol_for", vec![s], Ty::Symbol, Repr::F64);
            return Some(self.into_temp(rv, Ty::Symbol, Repr::F64));
        }
        None
    }

    fn has_symbol_fields(&self, t: &Ty) -> bool {
        match t.inner() {
            Ty::Shape(idx) => {
                if self.a.shapes[*idx as usize].fields.iter().any(|f| f.name.starts_with("@@")) {
                    return true;
                }
                self.a.widened.get(idx).is_some_and(|ws| {
                    ws.iter().any(|w| self.a.shapes[*w as usize].fields.iter().any(|f| f.name.starts_with("@@")))
                })
            }
            Ty::Class(c) => self.a.class_order.iter().any(|k| {
                crate::infer::Infer::derives_from(self.a, k, c)
                    && self
                        .a
                        .classes
                        .get(k)
                        .is_some_and(|ci| {
                            ci.fields
                                .iter()
                                .any(|f| f.name.starts_with("@@") && f.name != crate::infer::INSTANCE_PROTO_FIELD)
                        })
            }),
            _ => false,
        }
    }

    fn own_symbols(&mut self, o: &Operand, ty: &Ty, span: Span) -> R<RValue> {
        let sym_arr = Ty::Array(Arc::new(Ty::Symbol));
        let empty = || RValue::Array { elem: Ty::Symbol, elem_repr: Repr::F64, items: vec![], on_stack: false };
        if ty.is_opt() && !matches!(ty.inner(), Ty::Unknown | Ty::Any | Ty::Null | Ty::Undef | Ty::Void) {
            let nullish = self.is_nullish(o.clone(), ty);
            let (bad, ok) = (self.fresh(), self.fresh());
            self.terminate(Term::If { cond: nullish, then: bad, else_: ok });
            self.start(bad);
            let throws = self.rt_call("ts_keys_of_nothing", vec![], Ty::Array(Arc::new(Ty::Str)), Repr::F64);
            self.emit(StmtKind::Eval(throws));
            self.terminate(Term::Unreachable);
            self.start(ok);
            let inner = ty.inner().clone();
            let (rv, t, r) = self.convert(RValue::Use(o.clone()), ty.clone(), Repr::F64, &inner, Repr::F64);
            let unwrapped = self.materialise(rv, t.clone(), r);
            return self.own_symbols(&unwrapped, &t, span);
        }
        match ty.inner().clone() {
            Ty::Null | Ty::Undef | Ty::Void => {
                let throws = self.rt_call("ts_keys_of_nothing", vec![], Ty::Array(Arc::new(Ty::Str)), Repr::F64);
                self.emit(StmtKind::Eval(throws));
                Ok(empty())
            }
            Ty::Shape(idx) => {
                if !self.has_symbol_fields(&Ty::Shape(idx)) {
                    return Ok(empty());
                }
                let out = self.temp(sym_arr.clone(), Repr::F64);
                self.each_widened(o, idx, |b, value, layout| {
                    let fields = b.a.shapes[layout as usize].fields.clone();
                    let sym_fields: Vec<(usize, crate::infer::Field)> = fields
                        .into_iter()
                        .enumerate()
                        .filter(|(_, f)| f.name.starts_with("@@"))
                        .collect();
                    if sym_fields.is_empty() {
                        b.emit(StmtKind::Assign(Place::Local(out), empty()));
                        return Ok(());
                    }
                    let arr = b.into_temp(empty(), sym_arr.clone(), Repr::F64);
                    let owner = FieldOwner::Shape(layout);
                    let base = value.local();
                    for (i, field) in sym_fields {
                        let Some(sym_op) = b.symbol_operand_for_key(&field.name) else { continue };
                        let cond = if field.may_be_absent() {
                            base.and_then(|l| b.is_present(l, &owner, i as u32))
                        } else {
                            None
                        };
                        if let Some(cond) = cond {
                            let (push_b, skip_b) = (b.fresh(), b.fresh());
                            b.terminate(Term::If { cond, then: push_b, else_: skip_b });
                            b.start(push_b);
                            b.push_array(&arr, sym_op, &Ty::Symbol, Repr::F64);
                            b.terminate(Term::Goto(skip_b));
                            b.start(skip_b);
                        } else {
                            b.push_array(&arr, sym_op, &Ty::Symbol, Repr::F64);
                        }
                    }
                    b.emit(StmtKind::Assign(Place::Local(out), RValue::Use(arr)));
                    Ok(())
                })?;
                Ok(RValue::Use(Operand::Copy(Place::Local(out))))
            }
            Ty::Class(class) => {
                if !self.has_symbol_fields(&Ty::Class(class.clone())) {
                    return Ok(empty());
                }
                let arr = self.into_temp(empty(), sym_arr.clone(), Repr::F64);
                let base = o.local();
                self.each_class_layout(o, &class, false, |b, held| {
                    let owner = FieldOwner::Class(held.to_string());
                    let fields = b.a.classes[held].fields.clone();
                    for (i, field) in fields.into_iter().enumerate() {
                        if !field.name.starts_with("@@") || field.name == crate::infer::INSTANCE_PROTO_FIELD {
                            continue;
                        }
                        let Some(sym_op) = b.symbol_operand_for_key(&field.name) else { continue };
                        let cond = base.and_then(|l| b.is_present(l, &owner, i as u32));
                        if let Some(cond) = cond {
                            let (push_b, skip_b) = (b.fresh(), b.fresh());
                            b.terminate(Term::If { cond, then: push_b, else_: skip_b });
                            b.start(push_b);
                            b.push_array(&arr, sym_op, &Ty::Symbol, Repr::F64);
                            b.terminate(Term::Goto(skip_b));
                            b.start(skip_b);
                        } else {
                            b.push_array(&arr, sym_op, &Ty::Symbol, Repr::F64);
                        }
                    }
                    Ok(())
                })?;
                Ok(RValue::Use(arr))
            }
            Ty::Dict(_) => Ok(self.rt_call("ts_dict_own_symbols", vec![o.clone()], sym_arr, Repr::F64)),
            Ty::Iface(_) => {
                let (rv, t, r) = self.convert(RValue::Use(o.clone()), ty.clone(), Repr::F64, &Ty::Unknown, Repr::F64);
                let unk = self.materialise(rv, t, r);
                self.own_symbols(&unk, &Ty::Unknown, span)
            }
            Ty::Unknown | Ty::Any => {
                let unk = if matches!(ty.inner(), Ty::Unknown) && !ty.is_opt() {
                    o.clone()
                } else {
                    let (rv, t, r) = self.convert(RValue::Use(o.clone()), ty.clone(), Repr::F64, &Ty::Unknown, Repr::F64);
                    self.materialise(rv, t, r)
                };
                let helper = self.own_symbols_helper()?;
                Ok(self.user_call(helper, vec![unk], sym_arr, Repr::F64))
            }
            Ty::Sum(_) | Ty::Union(_) => {
                let whole = o.clone();
                let of = ty.inner().clone();
                let (rv, _, _) = self.dispatch_members(o.clone(), &of, sym_arr.clone(), Repr::F64, span, |b, member, mt| {
                    if mt == Ty::Described {
                        let (rv, t, r) = b.convert(RValue::Use(whole.clone()), of.clone(), Repr::F64, &Ty::Unknown, Repr::F64);
                        let cell = b.materialise(rv, t, r);
                        let helper = b.own_symbols_helper()?;
                        let call = b.user_call(helper, vec![cell], sym_arr.clone(), Repr::F64);
                        return Ok((call, sym_arr.clone(), Repr::F64));
                    }
                    let syms = b.own_symbols(&member, &mt, span)?;
                    Ok((syms, sym_arr.clone(), Repr::F64))
                })?;
                Ok(rv)
            }
            _ => Ok(empty()),
        }
    }

    fn own_symbols_helper(&mut self) -> R<String> {
        if let Some(name) = &self.own_symbols_helper {
            return Ok(name.clone());
        }
        let name = "ts.own_symbols.unknown".to_string();
        self.own_symbols_helper = Some(name.clone());
        if self.defer_witnesses {
            self.defer_helper(crate::build::DeferredHelper::OwnSymbols {
                name: name.clone(),
            });
            return Ok(name);
        }
        match self.build_own_symbols_body(&name) {
            Ok(body) => {
                self.extra.push(body);
                Ok(name)
            }
            Err(e) => {
                self.own_symbols_helper = None;
                Err(e)
            }
        }
    }

    pub(in crate::build) fn build_own_symbols_body(&mut self, name: &str) -> R<Body> {
        let saved = self.swap_out();
        let saved_unwind_entry = std::mem::take(&mut self.unwind_entry);
        let sym_arr = Ty::Array(Arc::new(Ty::Symbol));
        self.body = Body::new(name.to_string(), (sym_arr.clone(), Repr::F64));
        self.body.small = true;
        let val_l = self.body.new_local(Ty::Unknown, Repr::F64, None);
        self.body.params.push(val_l);
        let entry = self.fresh();
        self.start_entry(entry);
        let whole = Operand::Copy(Place::Local(val_l));
        let empty = || RValue::Array {
            elem: Ty::Symbol,
            elem_repr: Repr::F64,
            items: vec![],
            on_stack: false,
        };
        let built = (|| -> R<()> {
            let nullish = self.is_nullish(whole.clone(), &Ty::Unknown);
            let (bad, ok) = (self.fresh(), self.fresh());
            self.terminate(Term::If { cond: nullish, then: bad, else_: ok });
            self.start(bad);
            let throws = self.rt_call("ts_keys_of_nothing", vec![], Ty::Array(Arc::new(Ty::Str)), Repr::F64);
            self.emit(StmtKind::Eval(throws));
            self.terminate(Term::Unreachable);
            self.start(ok);

            let (rv, _, _) = self.dispatch_members(
                whole.clone(),
                &Ty::Unknown,
                sym_arr.clone(),
                Repr::F64,
                Span::default(),
                |b, member, mt| {
                    if mt == Ty::Described {
                        let out = b.temp(sym_arr.clone(), Repr::F64);
                        let join = b.fresh();
                        b.desc_switch(
                            &whole,
                            None,
                            join,
                            |b, t| b.has_symbol_fields(t),
                            |b, obj, holder| {
                                let syms = b.own_symbols(&obj, holder, Span::default())?;
                                b.emit(StmtKind::Assign(Place::Local(out), syms));
                                Ok(())
                            },
                        )?;
                        b.emit(StmtKind::Assign(Place::Local(out), empty()));
                        b.terminate(Term::Goto(join));
                        b.start(join);
                        return Ok((RValue::Use(Operand::Copy(Place::Local(out))), sym_arr.clone(), Repr::F64));
                    }
                    let syms = b.own_symbols(&member, &mt, Span::default())?;
                    Ok((syms, sym_arr.clone(), Repr::F64))
                },
            )?;
            let res = self.materialise(rv, sym_arr.clone(), Repr::F64);
            self.terminate(Term::Return(Some(res)));
            Ok(())
        })();
        let body = std::mem::replace(&mut self.body, Body::new(String::new(), (Ty::Void, Repr::Int)));
        self.unwind_entry = saved_unwind_entry;
        self.swap_in(saved);
        built?;
        Ok(body)
    }

    fn proto_kind_of(&self, ty: &Ty) -> i64 {
        match ty.inner() {
            Ty::Array(_) | Ty::Tuple(_) | Ty::MatchResult | Ty::TemplateStrings | Ty::Arguments => 1,
            Ty::Str | Ty::StrLit(_) | Ty::StrSet(_) => 2,
            Ty::Num | Ty::NumSet(_) => 3,
            Ty::Bool | Ty::BoolLit(_) => 4,
            Ty::Fn(_) => 5,
            Ty::Date => 6,
            Ty::RegExp | Ty::Regex => 7,
            Ty::Map(..) => 8,
            Ty::Set(_) => 9,
            Ty::Error => 10,
            Ty::Symbol | Ty::UniqueSym(_) => 11,
            Ty::BigInt => 12,
            Ty::TypedArray(_) => 13,
            Ty::Promise(_) => 14,
            Ty::Class(c) => {
                16 + self
                    .a
                    .class_order
                    .iter()
                    .position(|k| k == c)
                    .unwrap_or(0) as i64
            }
            _ => 0,
        }
    }

    fn obj_to_string_helper(&mut self) -> String {
        if let Some(name) = &self.obj_to_string_helper {
            return name.clone();
        }
        let name = "ts.unknown.obj_to_string".to_string();
        self.obj_to_string_helper = Some(name.clone());
        if self.defer_witnesses {
            self.defer_helper(crate::build::DeferredHelper::ObjToString {
                name: name.clone(),
            });
        } else {
            let body = self.build_obj_to_string_body(&name);
            self.extra.push(body);
        }
        name
    }

    pub(in crate::build) fn build_obj_to_string_body(&mut self, name: &str) -> Body {
        let saved = self.swap_out();
        self.body = Body::new(name.to_string(), (Ty::Str, Repr::F64));
        self.body.small = true;
        let recv_l = self.body.new_local(Ty::Unknown, Repr::F64, None);
        self.body.params.push(recv_l);
        let entry = self.fresh();
        self.start_entry(entry);
        let recv = Operand::Copy(Place::Local(recv_l));
        let out = self.temp(Ty::Str, Repr::F64);
        let default_s = self.intern("[object Object]");
        self.emit(StmtKind::Assign(Place::Local(out), RValue::Use(Operand::Const(Const::Str(default_s)))));
        let join = self.fresh();
        let is_undef = self.is_undefined(recv.clone(), &Ty::Unknown);
        let (undef_bb, check_tag) = (self.fresh(), self.fresh());
        self.terminate(Term::If { cond: is_undef, then: undef_bb, else_: check_tag });
        self.start(undef_bb);
        let undef_s = self.intern("[object Undefined]");
        self.emit(StmtKind::Assign(Place::Local(out), RValue::Use(Operand::Const(Const::Str(undef_s)))));
        self.terminate(Term::Goto(join));
        self.start(check_tag);
        let tag = self.into_temp(RValue::SumTag(recv.clone()), Ty::Num, Repr::Int);
        let slots = self.a.tagged_slots(&Ty::Unknown).expect("unknown slots");
        for (member, _, slot_tag) in slots {
            let cond = self.into_temp(
                RValue::Binary(BinOp::Eq, tag.clone(), Operand::Const(Const::Int(i64::from(slot_tag)))),
                Ty::Bool,
                Repr::Int,
            );
            let (hit, next) = (self.fresh(), self.fresh());
            self.terminate(Term::If { cond, then: hit, else_: next });
            self.start(hit);
            if member == Ty::Described {
                let built = self.desc_switch(&recv, None, join, |_, _| true, |b, _, holder| {
                    let s = b.intern(&object_to_string_tag(holder));
                    b.emit(StmtKind::Assign(Place::Local(out), RValue::Use(Operand::Const(Const::Str(s)))));
                    Ok(())
                });
                if let Err(e) = built {
                    self.record(e);
                }
                self.terminate(Term::Goto(join));
            } else {
                let s = self.intern(&object_to_string_tag(&member));
                self.emit(StmtKind::Assign(Place::Local(out), RValue::Use(Operand::Const(Const::Str(s)))));
                self.terminate(Term::Goto(join));
            }
            self.start(next);
        }
        self.terminate(Term::Goto(join));
        self.start(join);
        self.terminate(Term::Return(Some(Operand::Copy(Place::Local(out)))));
        let body = std::mem::replace(&mut self.body, Body::new(String::new(), (Ty::Void, Repr::Int)));
        self.swap_in(saved);
        body
    }

    fn proto_of_unknown_helper(&mut self) -> R<String> {
        let symbol = "ts.proto_of.unknown".to_string();
        if !self.lifted.insert(symbol.clone()) {
            return Ok(symbol);
        }
        if self.defer_witnesses {
            self.defer_helper(crate::build::DeferredHelper::ProtoOfUnknown {
                name: symbol.clone(),
            });
            return Ok(symbol);
        }
        match self.build_proto_of_unknown_body(&symbol) {
            Ok(body) => {
                self.extra.push(body);
                Ok(symbol)
            }
            Err(e) => {
                self.lifted.remove(&symbol);
                Err(e)
            }
        }
    }

    pub(in crate::build) fn build_proto_of_unknown_body(&mut self, name: &str) -> R<Body> {
        let saved = self.swap_out();
        let saved_unwind_entry = std::mem::take(&mut self.unwind_entry);
        self.body = Body::new(name.to_string(), (Ty::Unknown, Repr::F64));
        self.body.small = true;
        let input = self.body.new_local(Ty::Unknown, Repr::F64, None);
        self.body.params.push(input);
        let entry = self.fresh();
        self.start_entry(entry);
        let u = Operand::Copy(Place::Local(input));
        let built = (|| -> R<()> {
            if let Some((_, desc_tag)) = self.a.slot_of(&Ty::Unknown, &Ty::Described) {
                let is_nullish = self.is_nullish(u.clone(), &Ty::Unknown);
                let (nullish_bb, check_bb) = (self.fresh(), self.fresh());
                self.terminate(Term::If { cond: is_nullish, then: nullish_bb, else_: check_bb });

                self.start(nullish_bb);
                let throws = self.rt_call("ts_proto_of_unknown", vec![u.clone()], Ty::Unknown, Repr::F64);
                let res = self.into_temp(throws, Ty::Unknown, Repr::F64);
                self.terminate(Term::Return(Some(res)));

                self.start(check_bb);
                let tag = self.into_temp(RValue::SumTag(u.clone()), Ty::Num, Repr::Int);
                let is_desc = self.into_temp(
                    RValue::Binary(BinOp::Eq, tag, Operand::Const(Const::Int(i64::from(desc_tag)))),
                    Ty::Bool,
                    Repr::Int,
                );
                let (desc_bb, non_desc_bb) = (self.fresh(), self.fresh());
                self.terminate(Term::If { cond: is_desc, then: desc_bb, else_: non_desc_bb });

                self.start(desc_bb);
                let out = self.temp(Ty::Unknown, Repr::F64);
                let join = self.fresh();
                let self_sym = name.to_string();
                self.desc_switch(
                    &u,
                    None,
                    join,
                    |_, _| true,
                    |b, obj, holder| {
                        let rv = match holder {
                            Ty::Shape(s) if b.a.shapes[*s as usize].null_proto => {
                                b.convert(
                                    RValue::Use(Operand::Const(Const::Null)),
                                    Ty::Null,
                                    Repr::F64,
                                    &Ty::Unknown,
                                    Repr::F64,
                                )
                                .0
                            }
                            Ty::Shape(_) => b.rt_call("ts_object_prototype", vec![], Ty::Unknown, Repr::F64),
                            Ty::Dict(_) => {
                                let custom_rv = b.rt_call("ts_map_get_proto", vec![obj.clone()], Ty::Unknown, Repr::F64);
                                let custom = b.into_temp(custom_rv, Ty::Unknown, Repr::F64);
                                let has_custom = b.into_temp(
                                    RValue::Binary(BinOp::Ne, custom.clone(), Operand::Const(Const::Undef)),
                                    Ty::Bool,
                                    Repr::Int,
                                );
                                let (custom_bb, check_null_bb, null_bb, proto_bb, done_bb) =
                                    (b.fresh(), b.fresh(), b.fresh(), b.fresh(), b.fresh());
                                b.terminate(Term::If { cond: has_custom, then: custom_bb, else_: check_null_bb });
                                b.start(custom_bb);
                                b.emit(StmtKind::Assign(Place::Local(out), RValue::Use(custom)));
                                b.terminate(Term::Goto(done_bb));
                                b.start(check_null_bb);
                                let is_null = b.rt_call("ts_map_is_null_proto", vec![obj], Ty::Bool, Repr::Int);
                                let cond = b.into_temp(is_null, Ty::Bool, Repr::Int);
                                b.terminate(Term::If { cond, then: null_bb, else_: proto_bb });
                                b.start(null_bb);
                                let (nrv, _, _) = b.convert(
                                    RValue::Use(Operand::Const(Const::Null)),
                                    Ty::Null,
                                    Repr::F64,
                                    &Ty::Unknown,
                                    Repr::F64,
                                );
                                b.emit(StmtKind::Assign(Place::Local(out), nrv));
                                b.terminate(Term::Goto(done_bb));
                                b.start(proto_bb);
                                let prv = b.rt_call("ts_object_prototype", vec![], Ty::Unknown, Repr::F64);
                                b.emit(StmtKind::Assign(Place::Local(out), prv));
                                b.terminate(Term::Goto(done_bb));
                                b.start(done_bb);
                                return Ok(());
                            }
                            Ty::Class(c)
                                if b.a.classes.get(c).is_some_and(|ci| ci.instance_proto.is_some()) =>
                            {
                                let proto_idx = b.a.classes[c].instance_proto.as_ref().expect("checked").0;
                                let base = obj.local().expect("materialised class");
                                RValue::Load(Place::Field {
                                    base,
                                    index: proto_idx,
                                    owner: FieldOwner::Class(c.clone()),
                                })
                            }
                            Ty::Iface(_) => {
                                let (urv, _, _) = b.convert(
                                    RValue::Use(obj),
                                    holder.clone(),
                                    Repr::F64,
                                    &Ty::Unknown,
                                    Repr::F64,
                                );
                                let inner = b.materialise(urv, Ty::Unknown, Repr::F64);
                                b.user_call(self_sym.clone(), vec![inner], Ty::Unknown, Repr::F64)
                            }
                            other => {
                                let kind = b.proto_kind_of(other);
                                b.rt_call(
                                    "ts_builtin_prototype",
                                    vec![Operand::Const(Const::Int(kind))],
                                    Ty::Unknown,
                                    Repr::F64,
                                )
                            }
                        };
                        b.emit(StmtKind::Assign(Place::Local(out), rv));
                        Ok(())
                    },
                )?;
                let fallback = self.rt_call(
                    "ts_builtin_prototype",
                    vec![Operand::Const(Const::Int(0))],
                    Ty::Unknown,
                    Repr::F64,
                );
                self.emit(StmtKind::Assign(Place::Local(out), fallback));
                self.terminate(Term::Goto(join));
                self.start(join);
                self.terminate(Term::Return(Some(Operand::Copy(Place::Local(out)))));

                self.start(non_desc_bb);
                let dict_ty = Ty::Dict(Arc::new(Ty::Unknown));
                let (rv, test_ty, tr) = self.instance_value_test(u.clone(), &Ty::Unknown, &dict_ty)?;
                let is_dict = self.materialise(rv, test_ty, tr);
                let (rec_bb, rt_bb) = (self.fresh(), self.fresh());
                self.terminate(Term::If { cond: is_dict, then: rec_bb, else_: rt_bb });
                self.start(rec_bb);
                let dict_rv = self.sum_get(&Ty::Unknown, &dict_ty, u.clone());
                let dict_val = self.into_temp(dict_rv, dict_ty, Repr::F64);
                let custom_rv = self.rt_call("ts_map_get_proto", vec![dict_val], Ty::Unknown, Repr::F64);
                let custom = self.into_temp(custom_rv, Ty::Unknown, Repr::F64);
                let has_custom = self.into_temp(
                    RValue::Binary(BinOp::Ne, custom.clone(), Operand::Const(Const::Undef)),
                    Ty::Bool,
                    Repr::Int,
                );
                let custom_bb = self.fresh();
                self.terminate(Term::If { cond: has_custom, then: custom_bb, else_: rt_bb });
                self.start(custom_bb);
                self.terminate(Term::Return(Some(custom)));
                self.start(rt_bb);
            }
            let rv = self.rt_call("ts_proto_of_unknown", vec![u], Ty::Unknown, Repr::F64);
            let res = self.into_temp(rv, Ty::Unknown, Repr::F64);
            self.terminate(Term::Return(Some(res)));
            Ok(())
        })();
        let body = std::mem::replace(&mut self.body, Body::new(String::new(), (Ty::Void, Repr::Int)));
        self.unwind_entry = saved_unwind_entry;
        self.swap_in(saved);
        built?;
        Ok(body)
    }

    fn proto_of_value(&mut self, o: Operand, ty: &Ty, repr: Repr, span: Span) -> R<(RValue, Ty, Repr)> {
        match ty.inner().clone() {
            Ty::Null | Ty::Undef | Ty::Void => {
                let throws = self.rt_call("ts_keys_of_nothing", vec![], Ty::Array(Arc::new(Ty::Str)), Repr::F64);
                self.emit(StmtKind::Eval(throws));
                Ok(self.convert(RValue::Use(Operand::Const(Const::Null)), Ty::Null, Repr::F64, &Ty::Any, Repr::F64))
            }
            Ty::Shape(s) => {
                if self.a.shapes[s as usize].null_proto {
                    Ok(self.convert(
                        RValue::Use(Operand::Const(Const::Null)),
                        Ty::Null,
                        Repr::F64,
                        &Ty::Any,
                        Repr::F64,
                    ))
                } else {
                    let rv = self.rt_call("ts_object_prototype", vec![], Ty::Any, Repr::F64);
                    Ok((rv, Ty::Any, Repr::F64))
                }
            }
            Ty::Dict(_) => {
                let out = self.temp(Ty::Any, Repr::F64);
                let custom_rv = self.rt_call("ts_map_get_proto", vec![o.clone()], Ty::Any, Repr::F64);
                let custom = self.into_temp(custom_rv, Ty::Any, Repr::F64);
                let has_custom = self.into_temp(
                    RValue::Binary(BinOp::Ne, custom.clone(), Operand::Const(Const::Undef)),
                    Ty::Bool,
                    Repr::Int,
                );
                let (custom_bb, check_null_bb, null_bb, proto_bb, join) =
                    (self.fresh(), self.fresh(), self.fresh(), self.fresh(), self.fresh());
                self.terminate(Term::If { cond: has_custom, then: custom_bb, else_: check_null_bb });
                self.start(custom_bb);
                self.emit(StmtKind::Assign(Place::Local(out), RValue::Use(custom)));
                self.terminate(Term::Goto(join));
                self.start(check_null_bb);
                let is_null = self.rt_call("ts_map_is_null_proto", vec![o], Ty::Bool, Repr::Int);
                let cond = self.into_temp(is_null, Ty::Bool, Repr::Int);
                self.terminate(Term::If { cond, then: null_bb, else_: proto_bb });
                self.start(null_bb);
                let (nrv, _, _) = self.convert(
                    RValue::Use(Operand::Const(Const::Null)),
                    Ty::Null,
                    Repr::F64,
                    &Ty::Any,
                    Repr::F64,
                );
                self.emit(StmtKind::Assign(Place::Local(out), nrv));
                self.terminate(Term::Goto(join));
                self.start(proto_bb);
                let prv = self.rt_call("ts_object_prototype", vec![], Ty::Any, Repr::F64);
                self.emit(StmtKind::Assign(Place::Local(out), prv));
                self.terminate(Term::Goto(join));
                self.start(join);
                Ok((RValue::Use(Operand::Copy(Place::Local(out))), Ty::Any, Repr::F64))
            }
            Ty::Class(c) if self.a.classes.get(&c).is_some_and(|ci| ci.instance_proto.is_some()) => {
                let proto_idx = self.a.classes[&c].instance_proto.as_ref().expect("checked").0;
                let base = match o.local() {
                    Some(l) => l,
                    None => self
                        .into_temp(RValue::Use(o), Ty::Class(c.clone()), Repr::F64)
                        .local()
                        .expect("materialised class"),
                };
                let loaded = self.into_temp(
                    RValue::Load(Place::Field {
                        base,
                        index: proto_idx,
                        owner: FieldOwner::Class(c),
                    }),
                    Ty::Unknown,
                    Repr::F64,
                );
                Ok(self.convert(RValue::Use(loaded), Ty::Unknown, Repr::F64, &Ty::Any, Repr::F64))
            }
            Ty::Unknown | Ty::Any => {
                let helper = self.proto_of_unknown_helper()?;
                let (rv, _, _) = self.convert(RValue::Use(o), ty.clone(), repr, &Ty::Unknown, Repr::F64);
                let unk = self.materialise(rv, Ty::Unknown, Repr::F64);
                let res = self.user_call(helper, vec![unk], Ty::Any, Repr::F64);
                Ok((res, Ty::Any, Repr::F64))
            }
            Ty::Iface(_) => {
                let helper = self.proto_of_unknown_helper()?;
                let (rv, _, _) = self.convert(RValue::Use(o), ty.clone(), repr, &Ty::Unknown, Repr::F64);
                let unk = self.materialise(rv, Ty::Unknown, Repr::F64);
                let res = self.user_call(helper, vec![unk], Ty::Any, Repr::F64);
                Ok((res, Ty::Any, Repr::F64))
            }
            Ty::Sum(_) | Ty::Union(_) => {
                let whole = o.clone();
                let of = ty.inner().clone();
                self.dispatch_members(o, &of, Ty::Any, Repr::F64, span, |b, member, mt| {
                    if mt == Ty::Described {
                        let helper = b.proto_of_unknown_helper()?;
                        let (rv, _, _) = b.convert(RValue::Use(whole.clone()), of.clone(), Repr::F64, &Ty::Unknown, Repr::F64);
                        let unk = b.materialise(rv, Ty::Unknown, Repr::F64);
                        let res = b.user_call(helper, vec![unk], Ty::Any, Repr::F64);
                        return Ok((res, Ty::Any, Repr::F64));
                    }
                    b.proto_of_value(member, &mt, Repr::F64, span)
                })
            }
            other => {
                let kind = self.proto_kind_of(&other);
                let rv = self.rt_call(
                    "ts_builtin_prototype",
                    vec![Operand::Const(Const::Int(kind))],
                    Ty::Any,
                    Repr::F64,
                );
                Ok((rv, Ty::Any, Repr::F64))
            }
        }
    }
}

/// `Object.getOwnPropertyDescriptor(obj, key)` and `Reflect.getOwnPropertyDescriptor(obj, key)`.
pub fn get_own_property_descriptor<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let Some(oe) = cx.call.arguments.first().and_then(|a| a.as_expression()) else {
        return err(b.file, cx.span, "`getOwnPropertyDescriptor` needs an object");
    };
    let Some(ke) = cx.call.arguments.get(1).and_then(|a| a.as_expression()) else {
        return err(b.file, cx.span, "`getOwnPropertyDescriptor` needs a property name");
    };
    let Ty::Shape(desc_shape) = cx.ty.inner().clone() else {
        return err(b.file, cx.span, "`getOwnPropertyDescriptor` should return a descriptor layout");
    };
    let (ov, ot, or_) = b.expr(oe)?;
    let obj = b.materialise(ov, ot.clone(), or_);
    let (kv, kt, kr) = b.expr_as(ke, &Ty::Str, Repr::F64)?;
    let key = b.materialise(kv, kt, kr);
    let out = b.build_descriptor_for(obj, &ot, key, desc_shape, &cx.ty, cx.span)?;
    Ok((RValue::Use(out), cx.ty, Repr::F64))
}

/// `Object.getOwnPropertyDescriptors(obj)`.
pub fn get_own_property_descriptors<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let Some(oe) = cx.call.arguments.first().and_then(|a| a.as_expression()) else {
        return err(b.file, cx.span, "`getOwnPropertyDescriptors` needs an object");
    };
    let Ty::Dict(desc_ty) = cx.ty.inner().clone() else {
        return err(b.file, cx.span, "`getOwnPropertyDescriptors` should return a record of descriptors");
    };
    let Ty::Shape(desc_shape) = desc_ty.inner().clone() else {
        return err(b.file, cx.span, "`getOwnPropertyDescriptors` values should be descriptor layouts");
    };
    let (ov, ot, or_) = b.expr(oe)?;
    let obj = b.materialise(ov, ot.clone(), or_);
    let dict = b.dict_new(&desc_ty, cx.ty.clone());
    let dict = b.into_temp(dict, cx.ty.clone(), Repr::F64);
    match ot.inner() {
        Ty::Null | Ty::Undef | Ty::Void => {
            let throws = b.rt_call("ts_keys_of_nothing", vec![], Ty::Array(Arc::new(Ty::Str)), Repr::F64);
            b.emit(StmtKind::Eval(throws));
            return Ok((RValue::Use(dict), cx.ty, Repr::F64));
        }
        Ty::Num | Ty::Bool | Ty::BigInt => {
            return Ok((RValue::Use(dict), cx.ty, Repr::F64));
        }
        _ => {}
    }
    let desc_opt_ty = (*desc_ty).clone().opt();
    let keys = b.own_keys(&obj, &ot, cx.span)?;
    let keys_base = keys.local().expect("a temporary is a local");
    let span = cx.span;
    b.each_index(&keys, |b, index| {
        let k = b.into_temp(
            RValue::Load(Place::Index { base: keys_base, index: Box::new(index) }),
            Ty::Str,
            Repr::F64,
        );
        let desc = b.build_descriptor_for(obj.clone(), &ot, k.clone(), desc_shape, &desc_opt_ty, span)?;
        let present = b.into_temp(
            RValue::Binary(BinOp::Ne, desc.clone(), Operand::Const(Const::Undef)),
            Ty::Bool,
            Repr::Int,
        );
        let (store, skip) = (b.fresh(), b.fresh());
        b.terminate(Term::If { cond: present, then: store, else_: skip });
        b.start(store);
        let (rv, t, r) = b.convert(RValue::Use(desc), desc_opt_ty.clone(), Repr::F64, &desc_ty, Repr::F64);
        let val = b.materialise(rv, t, r);
        b.dict_set(dict.clone(), k, val);
        b.terminate(Term::Goto(skip));
        b.start(skip);
        Ok(())
    })?;
    // Non-enumerable own properties that `Object.keys` omits.
    let mut extra_keys: Vec<String> = Vec::new();
    match ot.inner() {
        Ty::Array(_) | Ty::Str | Ty::StrLit(_) | Ty::StrSet(_) | Ty::Tuple(_) => {
            extra_keys.push("length".into());
        }
        Ty::Fn(_) => {
            extra_keys.push("length".into());
            extra_keys.push("name".into());
        }
        Ty::Class(cname) => {
            if let Some(ci) = b.a.classes.get(cname) {
                let mut hidden: Vec<String> = ci.hidden.iter().cloned().collect();
                hidden.sort();
                extra_keys.extend(hidden);
            }
        }
        _ => {}
    }
    for name in extra_keys {
        let k = Operand::Const(Const::Str(b.intern(&name)));
        let desc = b.build_descriptor_for(obj.clone(), &ot, k.clone(), desc_shape, &desc_opt_ty, span)?;
        let present = b.into_temp(
            RValue::Binary(BinOp::Ne, desc.clone(), Operand::Const(Const::Undef)),
            Ty::Bool,
            Repr::Int,
        );
        let (store, skip) = (b.fresh(), b.fresh());
        b.terminate(Term::If { cond: present, then: store, else_: skip });
        b.start(store);
        let (rv, t, r) = b.convert(RValue::Use(desc), desc_opt_ty.clone(), Repr::F64, &desc_ty, Repr::F64);
        let val = b.materialise(rv, t, r);
        b.dict_set(dict.clone(), k, val);
        b.terminate(Term::Goto(skip));
        b.start(skip);
    }
    Ok((RValue::Use(dict), cx.ty, Repr::F64))
}

impl<'a> Builder<'a> {
    fn make_descriptor_object(
        &mut self,
        shape: u32,
        value: Operand,
        writable: bool,
        enumerable: Operand,
        configurable: bool,
    ) -> RValue {
        let mut present = crate::mir::Presence::default();
        let shape_fields = self.a.shapes[shape as usize].fields.clone();
        let fields = shape_fields
            .iter()
            .enumerate()
            .map(|(i, f)| match f.name.as_str() {
                "value" => {
                    present.set(i);
                    let (rv, t, r) = self.convert(RValue::Use(value.clone()), Ty::Unknown, Repr::F64, &f.ty, f.repr);
                    self.materialise(rv, t, r)
                }
                "writable" => {
                    present.set(i);
                    let (rv, t, r) = self.convert(
                        RValue::Use(Operand::Const(Const::Bool(writable))),
                        Ty::Bool,
                        Repr::Int,
                        &f.ty,
                        f.repr,
                    );
                    self.materialise(rv, t, r)
                }
                "enumerable" => {
                    present.set(i);
                    let (rv, t, r) = self.convert(
                        RValue::Use(enumerable.clone()),
                        Ty::Bool,
                        Repr::Int,
                        &f.ty,
                        f.repr,
                    );
                    self.materialise(rv, t, r)
                }
                "configurable" => {
                    present.set(i);
                    let (rv, t, r) = self.convert(
                        RValue::Use(Operand::Const(Const::Bool(configurable))),
                        Ty::Bool,
                        Repr::Int,
                        &f.ty,
                        f.repr,
                    );
                    self.materialise(rv, t, r)
                }
                "get" | "set" => Operand::Const(Const::Undef),
                _ => zero_of(&f.ty, f.repr),
            })
            .collect();
        RValue::Object {
            shape,
            fields,
            present,
            spread: Vec::new(),
            on_stack: false,
        }
    }

    pub(in crate::build) fn build_descriptor_for(
        &mut self,
        obj: Operand,
        ty: &Ty,
        key: Operand,
        desc_shape: u32,
        out_ty: &Ty,
        span: Span,
    ) -> R<Operand> {
        let out = self.temp(out_ty.clone(), Repr::F64);
        let desc_ty = Ty::Shape(desc_shape);
        match ty.inner().clone() {
            Ty::Null | Ty::Undef | Ty::Void => {
                let throws = self.rt_call("ts_keys_of_nothing", vec![], Ty::Array(Arc::new(Ty::Str)), Repr::F64);
                self.emit(StmtKind::Eval(throws));
                self.emit(StmtKind::Assign(Place::Local(out), RValue::Use(Operand::Const(Const::Undef))));
            }
            Ty::Num | Ty::Bool | Ty::BigInt => {
                self.emit(StmtKind::Assign(Place::Local(out), RValue::Use(Operand::Const(Const::Undef))));
            }
            Ty::Array(elem) => {
                let base = obj.local().expect("materialised array is a local");
                let len = self.into_temp(RValue::Len(obj), Ty::Num, Repr::Int);
                let is_len = self.key_is(&key, "length");
                let (at_len, check_idx, at_idx, miss, join) =
                    (self.fresh(), self.fresh(), self.fresh(), self.fresh(), self.fresh());
                self.terminate(Term::If { cond: is_len, then: at_len, else_: check_idx });

                self.start(at_len);
                let (rv, t, r) = self.convert(RValue::Use(len.clone()), Ty::Num, Repr::Int, &Ty::Any, Repr::F64);
                let v = self.materialise(rv, t, r);
                let d = self.make_descriptor_object(desc_shape, v, true, Operand::Const(Const::Bool(false)), false);
                let (rv, _, _) = self.convert(d, desc_ty.clone(), Repr::F64, out_ty, Repr::F64);
                self.emit(StmtKind::Assign(Place::Local(out), rv));
                self.terminate(Term::Goto(join));

                self.start(check_idx);
                let index = self.rt_call("ts_index_key", vec![key], Ty::Num, Repr::Int);
                let index = self.into_temp(index, Ty::Num, Repr::Int);
                let low = self.into_temp(RValue::Binary(BinOp::Ge, index.clone(), Operand::Const(Const::Int(0))), Ty::Bool, Repr::Int);
                let high = self.into_temp(RValue::Binary(BinOp::Lt, index.clone(), len), Ty::Bool, Repr::Int);
                let inside = self.into_temp(RValue::Binary(BinOp::BitAnd, low, high), Ty::Bool, Repr::Int);
                self.terminate(Term::If { cond: inside, then: at_idx, else_: miss });

                self.start(at_idx);
                let er = self.elem_r(&elem);
                let load = RValue::Load(Place::Index { base, index: Box::new(index) });
                let (rv, t, r) = self.convert(load, (*elem).clone(), er, &Ty::Any, Repr::F64);
                let v = self.materialise(rv, t, r);
                let d = self.make_descriptor_object(desc_shape, v, true, Operand::Const(Const::Bool(true)), true);
                let (rv, _, _) = self.convert(d, desc_ty, Repr::F64, out_ty, Repr::F64);
                self.emit(StmtKind::Assign(Place::Local(out), rv));
                self.terminate(Term::Goto(join));

                self.start(miss);
                self.emit(StmtKind::Assign(Place::Local(out), RValue::Use(Operand::Const(Const::Undef))));
                self.terminate(Term::Goto(join));

                self.start(join);
            }
            Ty::Str | Ty::StrLit(_) | Ty::StrSet(_) => {
                let len = self.into_temp(RValue::Len(obj.clone()), Ty::Num, Repr::Int);
                let is_len = self.key_is(&key, "length");
                let (at_len, check_idx, at_idx, miss, join) =
                    (self.fresh(), self.fresh(), self.fresh(), self.fresh(), self.fresh());
                self.terminate(Term::If { cond: is_len, then: at_len, else_: check_idx });

                self.start(at_len);
                let (rv, t, r) = self.convert(RValue::Use(len.clone()), Ty::Num, Repr::Int, &Ty::Any, Repr::F64);
                let v = self.materialise(rv, t, r);
                let d = self.make_descriptor_object(desc_shape, v, false, Operand::Const(Const::Bool(false)), false);
                let (rv, _, _) = self.convert(d, desc_ty.clone(), Repr::F64, out_ty, Repr::F64);
                self.emit(StmtKind::Assign(Place::Local(out), rv));
                self.terminate(Term::Goto(join));

                self.start(check_idx);
                let index = self.rt_call("ts_index_key", vec![key], Ty::Num, Repr::Int);
                let index = self.into_temp(index, Ty::Num, Repr::Int);
                let low = self.into_temp(RValue::Binary(BinOp::Ge, index.clone(), Operand::Const(Const::Int(0))), Ty::Bool, Repr::Int);
                let high = self.into_temp(RValue::Binary(BinOp::Lt, index.clone(), len), Ty::Bool, Repr::Int);
                let inside = self.into_temp(RValue::Binary(BinOp::BitAnd, low, high), Ty::Bool, Repr::Int);
                self.terminate(Term::If { cond: inside, then: at_idx, else_: miss });

                self.start(at_idx);
                let (idx_rv, _, _) = self.convert(RValue::Use(index), Ty::Num, Repr::Int, &Ty::Num, Repr::F64);
                let idx_f64 = self.materialise(idx_rv, Ty::Num, Repr::F64);
                let ch = self.rt_call("ts_str_char_at", vec![obj, idx_f64], Ty::Str, Repr::F64);
                let (rv, t, r) = self.convert(ch, Ty::Str, Repr::F64, &Ty::Any, Repr::F64);
                let v = self.materialise(rv, t, r);
                let d = self.make_descriptor_object(desc_shape, v, false, Operand::Const(Const::Bool(true)), false);
                let (rv, _, _) = self.convert(d, desc_ty, Repr::F64, out_ty, Repr::F64);
                self.emit(StmtKind::Assign(Place::Local(out), rv));
                self.terminate(Term::Goto(join));

                self.start(miss);
                self.emit(StmtKind::Assign(Place::Local(out), RValue::Use(Operand::Const(Const::Undef))));
                self.terminate(Term::Goto(join));

                self.start(join);
            }
            Ty::Tuple(parts) => {
                let base = obj.local().expect("materialised tuple is a local");
                let Some(&tshape) = self.a.tuple_shape.get(parts.as_slice()) else {
                    return err(self.file, span, "this tuple type has no layout");
                };
                let join = self.fresh();
                let is_len = self.key_is(&key, "length");
                let (at_len, mut next) = (self.fresh(), self.fresh());
                self.terminate(Term::If { cond: is_len, then: at_len, else_: next });

                self.start(at_len);
                let (rv, t, r) = self.convert(
                    RValue::Use(Operand::Const(Const::Int(parts.len() as i64))),
                    Ty::Num,
                    Repr::Int,
                    &Ty::Any,
                    Repr::F64,
                );
                let v = self.materialise(rv, t, r);
                let d = self.make_descriptor_object(desc_shape, v, true, Operand::Const(Const::Bool(false)), false);
                let (rv, _, _) = self.convert(d, desc_ty.clone(), Repr::F64, out_ty, Repr::F64);
                self.emit(StmtKind::Assign(Place::Local(out), rv));
                self.terminate(Term::Goto(join));

                for (i, part) in parts.iter().enumerate() {
                    self.start(next);
                    let cond = self.key_is(&key, &i.to_string());
                    let hit = self.fresh();
                    next = self.fresh();
                    self.terminate(Term::If { cond, then: hit, else_: next });

                    self.start(hit);
                    let load = RValue::Load(Place::Field {
                        base,
                        index: i as u32,
                        owner: FieldOwner::Shape(tshape),
                    });
                    let fr = self.a.shapes[tshape as usize].fields[i].repr;
                    let (rv, t, r) = self.convert(load, part.clone(), fr, &Ty::Any, Repr::F64);
                    let v = self.materialise(rv, t, r);
                    let d = self.make_descriptor_object(desc_shape, v, true, Operand::Const(Const::Bool(true)), true);
                    let (rv, _, _) = self.convert(d, desc_ty.clone(), Repr::F64, out_ty, Repr::F64);
                    self.emit(StmtKind::Assign(Place::Local(out), rv));
                    self.terminate(Term::Goto(join));
                }
                self.start(next);
                self.emit(StmtKind::Assign(Place::Local(out), RValue::Use(Operand::Const(Const::Undef))));
                self.terminate(Term::Goto(join));
                self.start(join);
            }
            Ty::TypedArray(ta) => {
                let len = self.into_temp(RValue::Len(obj.clone()), Ty::Num, Repr::Int);
                let index = self.rt_call("ts_index_key", vec![key], Ty::Num, Repr::Int);
                let index = self.into_temp(index, Ty::Num, Repr::Int);
                let low = self.into_temp(RValue::Binary(BinOp::Ge, index.clone(), Operand::Const(Const::Int(0))), Ty::Bool, Repr::Int);
                let high = self.into_temp(RValue::Binary(BinOp::Lt, index.clone(), len), Ty::Bool, Repr::Int);
                let inside = self.into_temp(RValue::Binary(BinOp::BitAnd, low, high), Ty::Bool, Repr::Int);
                let (at_idx, miss, join) = (self.fresh(), self.fresh(), self.fresh());
                self.terminate(Term::If { cond: inside, then: at_idx, else_: miss });

                self.start(at_idx);
                let et = ta.elem_ty();
                let er = if ta.is_float() { Repr::F64 } else { Repr::Int };
                let base = obj.local().expect("materialised typed array is a local");
                let load = RValue::Load(Place::Index { base, index: Box::new(index) });
                let (rv, t, r) = self.convert(load, et, er, &Ty::Any, Repr::F64);
                let v = self.materialise(rv, t, r);
                let d = self.make_descriptor_object(desc_shape, v, true, Operand::Const(Const::Bool(true)), true);
                let (rv, _, _) = self.convert(d, desc_ty, Repr::F64, out_ty, Repr::F64);
                self.emit(StmtKind::Assign(Place::Local(out), rv));
                self.terminate(Term::Goto(join));

                self.start(miss);
                self.emit(StmtKind::Assign(Place::Local(out), RValue::Use(Operand::Const(Const::Undef))));
                self.terminate(Term::Goto(join));
                self.start(join);
            }
            Ty::Fn(_) => {
                let join = self.fresh();
                for meta in ["name", "length"] {
                    let Some((rv, mt)) = self.function_meta(obj.clone(), ty, meta) else { continue };
                    let cond = self.key_is(&key, meta);
                    let (found, next) = (self.fresh(), self.fresh());
                    self.terminate(Term::If { cond, then: found, else_: next });

                    self.start(found);
                    let (rv, t, r) = self.convert(rv, mt, Repr::F64, &Ty::Any, Repr::F64);
                    let v = self.materialise(rv, t, r);
                    let d = self.make_descriptor_object(desc_shape, v, false, Operand::Const(Const::Bool(false)), true);
                    let (rv, _, _) = self.convert(d, desc_ty.clone(), Repr::F64, out_ty, Repr::F64);
                    self.emit(StmtKind::Assign(Place::Local(out), rv));
                    self.terminate(Term::Goto(join));
                    self.start(next);
                }
                let has = self.rt_call("ts_function_property_has", vec![obj.clone(), key.clone()], Ty::Bool, Repr::Int);
                let has = self.into_temp(has, Ty::Bool, Repr::Int);
                let (hit_prop, miss) = (self.fresh(), self.fresh());
                self.terminate(Term::If { cond: has, then: hit_prop, else_: miss });

                self.start(hit_prop);
                let val = self.rt_call(
                    "ts_function_property_get",
                    vec![obj, key, Operand::Const(Const::Int(1))],
                    Ty::Any,
                    Repr::F64,
                );
                let v = self.into_temp(val, Ty::Any, Repr::F64);
                let d = self.make_descriptor_object(desc_shape, v, true, Operand::Const(Const::Bool(true)), true);
                let (rv, _, _) = self.convert(d, desc_ty, Repr::F64, out_ty, Repr::F64);
                self.emit(StmtKind::Assign(Place::Local(out), rv));
                self.terminate(Term::Goto(join));

                self.start(miss);
                self.emit(StmtKind::Assign(Place::Local(out), RValue::Use(Operand::Const(Const::Undef))));
                self.terminate(Term::Goto(join));
                self.start(join);
            }
            Ty::Unknown | Ty::Sum(_) | Ty::Union(_) => {
                let (rv, _, _) = self.dispatch_members(obj, ty.inner(), out_ty.clone(), Repr::F64, span, |b, member, mt| {
                    if mt == Ty::Described {
                        // A boxed value with fields is checked via `object_has_property` / `property_getter`.
                        return Ok((RValue::Use(Operand::Const(Const::Undef)), out_ty.clone(), Repr::F64));
                    }
                    let got = b.build_descriptor_for(member, &mt, key.clone(), desc_shape, out_ty, span)?;
                    Ok((RValue::Use(got), out_ty.clone(), Repr::F64))
                })?;
                self.emit(StmtKind::Assign(Place::Local(out), rv));
            }
            Ty::Shape(_) | Ty::Dict(_) | Ty::Class(_) | Ty::Iface(_) => {
                let has = self.object_has_property(obj.clone(), ty, key.clone(), false)?;
                let has = self.into_temp(has, Ty::Bool, Repr::Int);
                let (found, miss, join) = (self.fresh(), self.fresh(), self.fresh());
                self.terminate(Term::If { cond: has, then: found, else_: miss });

                self.start(found);
                let getter = self.property_getter(ty)?;
                let val_call = RValue::Call {
                    func: Callee::Static(getter),
                    args: vec![obj, key.clone(), Operand::Const(Const::Int(1))],
                };
                let val = self.into_temp(val_call, Ty::Any, Repr::F64);
                let mut enumerable = Operand::Const(Const::Bool(true));
                if let Ty::Class(cname) = ty.inner()
                    && let Some(ci) = self.a.classes.get(cname)
                    && !ci.hidden.is_empty()
                {
                    let mut hidden_names: Vec<String> = ci.hidden.iter().cloned().collect();
                    hidden_names.sort();
                    for h in hidden_names {
                        let is_h = self.key_is(&key, &h);
                        let not_h = self.into_temp(RValue::Unary(UnOp::Not, is_h), Ty::Bool, Repr::Int);
                        enumerable = self.into_temp(RValue::Binary(BinOp::BitAnd, enumerable, not_h), Ty::Bool, Repr::Int);
                    }
                }
                let d = self.make_descriptor_object(desc_shape, val, true, enumerable, true);
                let (rv, _, _) = self.convert(d, desc_ty, Repr::F64, out_ty, Repr::F64);
                self.emit(StmtKind::Assign(Place::Local(out), rv));
                self.terminate(Term::Goto(join));

                self.start(miss);
                self.emit(StmtKind::Assign(Place::Local(out), RValue::Use(Operand::Const(Const::Undef))));
                self.terminate(Term::Goto(join));

                self.start(join);
            }
            other => {
                return err(
                    self.file,
                    span,
                    format!("`getOwnPropertyDescriptor` over `{}` is not built", self.a.show(&other)),
                );
            }
        }
        Ok(Operand::Copy(Place::Local(out)))
    }
}

/// Why a walk of a slot's value into `into` is refused: the slot may hold a
/// value of a wider layout, whose property past the slot's own is of a type
/// `into` cannot hold, and node's answer has it.
pub(in crate::build) fn widened_misfit(what: &str, a: &crate::infer::Analysis, slot: u32, layout: u32, name: &str, got: &Ty, into: &Ty) -> String {
    format!(
        "{what} a `{}` into a `{}` would write a `{}` held in its place, whose `{name}` is a `{}`; \
         node's answer holds it, so name the wider type where this reads it",
        a.show(&Ty::Shape(slot)),
        a.show(into),
        a.show(&Ty::Shape(layout)),
        a.show(got),
    )
}
