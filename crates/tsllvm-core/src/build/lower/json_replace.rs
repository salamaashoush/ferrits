//! `JSON.stringify` with a replacer, which is the one form the layout cannot
//! write where the call is.
//!
//! A replacer is handed every value as the plain thing a program sees and may
//! answer anything at all, so what is written is decided a value at a time
//! while the program runs. The value is therefore made plain first, by a walk
//! emitted from its type exactly as the writer's is, with each `toJSON` called
//! on the way; and what writes it is a function emitted once a program, which
//! asks the replacer before each property and each element as the standard's
//! `SerializeJSONProperty` does.

use std::sync::Arc;
use super::super::*;
use super::json::JsonKey;

impl<'a> Builder<'a> {
    /// The plain value a typed one is to a replacer: a record for an object,
    /// an array of them for a list, and `undefined` for what has no document.
    pub(in crate::build) fn json_plain(&mut self, w: &Operand, v: Operand, ty: &Ty, repr: Repr, span: Span) -> R<Operand> {
        let slots = Ty::Array(Arc::new(Ty::Unknown));
        let table = Ty::Dict(Arc::new(Ty::Unknown));
        if let Ty::Opt(inner, nullish) = ty {
            let out = self.temp(Ty::Unknown, Repr::F64);
            let join = self.fresh();
            for (allowed, test, absent, of) in [
                (nullish.undef, crate::ty::Nullish::UNDEF, Const::Undef, Ty::Undef),
                (nullish.null, crate::ty::Nullish::NULL, Const::Null, Ty::Null),
            ] {
                if !allowed { continue; }
                let missing = self.nullish_test(v.clone(), test);
                let (gone, here) = (self.fresh(), self.fresh());
                self.terminate(Term::If { cond: missing, then: gone, else_: here });
                self.start(gone);
                let (rv, _, _) = self.convert(RValue::Use(Operand::Const(absent)), of, Repr::F64, &Ty::Unknown, Repr::F64);
                self.emit(StmtKind::Assign(Place::Local(out), rv));
                self.terminate(Term::Goto(join));
                self.start(here);
            }
            let inner = (**inner).clone();
            let held = if crate::ty::opt_boxed(&inner) {
                self.into_temp(RValue::Unbox(v, inner.clone()), inner.clone(), Repr::F64)
            } else {
                v
            };
            let plain = self.json_plain(w, held, &inner, Repr::F64, span)?;
            self.emit(StmtKind::Assign(Place::Local(out), RValue::Use(plain)));
            self.terminate(Term::Goto(join));
            self.start(join);
            return Ok(Operand::Copy(Place::Local(out)));
        }
        if matches!(ty, Ty::Shape(_) | Ty::Class(_)) && self.json_recursive(ty) {
            if self.json_defining.as_ref() == Some(ty) {
                self.json_defining = None;
            } else {
                let plainer = self.json_plainer(ty, span)?;
                let key = self.json_key_operand();
                let call = self.user_call(plainer, vec![w.clone(), v, key], Ty::Unknown, Repr::F64);
                return Ok(self.into_temp(call, Ty::Unknown, Repr::F64));
            }
        }
        let plain = match ty {
            Ty::Unknown | Ty::Any => return Ok(v),
            Ty::Fn(_) | Ty::Symbol | Ty::UniqueSym(_) | Ty::Void | Ty::Undef => return Ok(Operand::Const(Const::Undef)),
            Ty::BigInt => {
                let call = self.rt_call("ts_json_bigint", vec![w.clone()], Ty::Void, Repr::Int);
                self.emit(StmtKind::Eval(call));
                self.terminate(Term::Unreachable);
                let dead = self.fresh();
                self.start(dead);
                return Ok(Operand::Const(Const::Undef));
            }
            Ty::Date => self.rt_call("ts_json_date_unknown", vec![v], Ty::Unknown, Repr::F64),
            // A `Map` and a `Set` reach the replacer as themselves: it is
            // what answers `[...value]` for one, and it asks `instanceof` to
            // know. One it leaves alone is written `{}` by the walk.
            //
            // Into a temporary of its own first. Every other arm builds a new
            // value out of what it reads and may read it borrowed; this one
            // keeps the object, so the tree has to hold a reference to it.
            Ty::Map(..) | Ty::Set(_) => {
                let kept = self.into_temp(RValue::Use(v), ty.clone(), repr);
                self.convert(RValue::Use(kept), ty.clone(), repr, &Ty::Unknown, Repr::F64).0
            }
            Ty::Promise(_) | Ty::Regex => {
                let record = self.dict_new(&Ty::Unknown, table.clone());
                let record = self.into_temp(record, table.clone(), Repr::F64);
                self.convert(RValue::Use(record), table, Repr::F64, &Ty::Unknown, Repr::F64).0
            }
            Ty::Array(elem) => {
                let Some(base) = v.local() else {
                    return err(self.file, span, "writing this array is not supported yet in the MIR builder");
                };
                let elem = (**elem).clone();
                let er = self.elem_r(&elem);
                let out = self.into_temp(RValue::Array { elem: Ty::Unknown, elem_repr: Repr::F64, items: Vec::new(), on_stack: false }, slots.clone(), Repr::F64);
                let tracked = self.json_tracking;
                if tracked {
                    let ctor = Operand::Const(Const::Str(self.intern("Array")));
                    let enter = self.rt_call("ts_json_enter", vec![w.clone(), v.clone(), ctor], Ty::Void, Repr::Int);
                    self.emit(StmtKind::Eval(enter));
                }
                let outer = self.json_key.clone();
                let walked = self.each_index(&v, |b, index| {
                    let Some(at) = index.local() else { return err(b.file, span, "an index is a local here") };
                    if tracked {
                        let hop = b.rt_call("ts_json_at", vec![w.clone(), index.clone()], Ty::Void, Repr::Int);
                        b.emit(StmtKind::Eval(hop));
                    }
                    let item = b.borrow_temp(RValue::Load(Place::Index { base, index: Box::new(index) }), elem.clone(), er, base);
                    b.json_key = JsonKey::Index(at);
                    let plain = b.json_plain(w, item, &elem, er, span)?;
                    b.push_array(&out, plain, &Ty::Unknown, Repr::F64);
                    Ok(())
                });
                self.json_key = outer;
                walked?;
                if tracked {
                    let leave = self.rt_call("ts_json_leave", vec![w.clone()], Ty::Void, Repr::Int);
                    self.emit(StmtKind::Eval(leave));
                }
                self.convert(RValue::Use(out), slots, Repr::F64, &Ty::Unknown, Repr::F64).0
            }
            Ty::Tuple(items) => {
                let items = items.clone();
                let out = self.into_temp(RValue::Array { elem: Ty::Unknown, elem_repr: Repr::F64, items: Vec::new(), on_stack: false }, slots.clone(), Repr::F64);
                let Some(base) = v.local() else {
                    return err(self.file, span, "writing this tuple is not supported yet in the MIR builder");
                };
                self.walk_tuple(&v, &items, |b, _, ty, load| {
                    let item = b.borrow_temp(load, ty.clone(), Repr::F64, base);
                    let plain = b.json_plain(w, item, ty, Repr::F64, span)?;
                    b.push_array(&out, plain, &Ty::Unknown, Repr::F64);
                    Ok(())
                })?;
                self.convert(RValue::Use(out), slots, Repr::F64, &Ty::Unknown, Repr::F64).0
            }
            Ty::Dict(elem) => {
                let elem = (**elem).clone();
                let record = self.dict_new(&Ty::Unknown, table.clone());
                let record = self.into_temp(record, table.clone(), Repr::F64);
                let names = Ty::Array(Arc::new(Ty::Str));
                let keys = self.rt_call("ts_record_keys", vec![v.clone()], names.clone(), Repr::F64);
                let keys = self.into_temp(keys, names, Repr::F64);
                let key_base = keys.local().expect("`into_temp` answers a local");
                let outer = self.json_key.clone();
                let walked = self.each_index(&keys, |b, index| {
                    let key = b.into_temp(RValue::Load(Place::Index { base: key_base, index: Box::new(index) }), Ty::Str, Repr::F64);
                    let held = elem.clone().opt();
                    let item = b.dict_get(v.clone(), key.clone(), &elem, held.clone(), Repr::F64);
                    let item = b.into_temp(item, held.clone(), Repr::F64);
                    b.json_key = JsonKey::Held(key.clone());
                    let plain = b.json_plain(w, item, &held, Repr::F64, span)?;
                    b.dict_set(record.clone(), key, plain);
                    Ok(())
                });
                self.json_key = outer;
                walked?;
                self.convert(RValue::Use(record), table, Repr::F64, &Ty::Unknown, Repr::F64).0
            }
            Ty::Class(cname) if self.a.classes.get(cname).is_some_and(|ci| ci.methods.get("toJSON").is_some_and(crate::infer::json_to_json)) => {
                let ci = self.a.classes[cname].clone();
                let sig = ci.methods["toJSON"].clone();
                let slot = crate::infer::VSlot::Method("toJSON".into());
                let callee = self.method_callee(cname, &slot, v.clone(), &sig.ll_name);
                let mut args = vec![v];
                let keyed = !sig.rest && !sig.params.is_empty();
                if keyed {
                    let key = self.json_key_operand();
                    let (key, _, _) = self.convert(RValue::Use(key), Ty::Str, Repr::F64, &sig.params[0], sig.param_repr[0]);
                    args.push(self.materialise(key, sig.params[0].clone(), sig.param_repr[0]));
                    self.pad_argument_slots(&mut args, &sig.params, &sig.param_repr);
                    args.push(Operand::Const(Const::Int(1)));
                }
                let answer = self.call_with(callee, args, sig.ret.clone(), sig.ret_repr);
                let answer = self.into_temp(answer, sig.ret.clone(), sig.ret_repr);
                return self.json_plain(w, answer, &sig.ret, sig.ret_repr, span);
            }
            Ty::Shape(_) | Ty::Class(_) => {
                let Some(base) = v.local() else {
                    return err(self.file, span, "writing this object is not supported yet in the MIR builder");
                };
                let record = self.dict_new(&Ty::Unknown, table.clone());
                let record = self.into_temp(record, table.clone(), Repr::F64);
                let outer = self.json_key.clone();
                match ty {
                    Ty::Shape(i) => {
                        let v = Operand::Copy(Place::Local(base));
                        self.each_widened(&v, *i, |b, value, layout| {
                            let Some(base) = value.local() else { return Ok(()) };
                            let shape = b.a.shapes[layout as usize].clone();
                            let owner = FieldOwner::Shape(layout);
                            b.each_key_order(base, layout, |b, entry| {
                                let keys = match entry {
                                    Entry::Declared(keys, _) => keys,
                                    // Already the plain value a replacer is
                                    // handed, and left out where it holds
                                    // `undefined` as a field is.
                                    Entry::Other { key, value } => {
                                        let missing = b.is_undefined(value.clone(), &Ty::Unknown);
                                        let (set, next) = (b.fresh(), b.fresh());
                                        b.terminate(Term::If { cond: missing, then: next, else_: set });
                                        b.start(set);
                                        b.dict_set(record.clone(), key, value);
                                        b.terminate(Term::Goto(next));
                                        b.start(next);
                                        return Ok(());
                                    }
                                };
                                let ordered: Vec<_> = keys.iter()
                                    .filter_map(|name| shape.fields.iter().position(|f| &f.name == name))
                                    .map(|at| (at as u32, shape.fields[at].clone())).collect();
                                b.json_plain_fields(w, base, &owner, ordered, &record, span)
                            })
                        })?;
                    }
                    Ty::Class(c) => {
                        let ci = self.a.classes[c].clone();
                        let listed = ci.fields.iter().enumerate().filter(|(_, f)| ci.json_field(&f.name))
                            .map(|(at, f)| (at as u32, f.clone())).collect();
                        self.json_plain_fields(w, base, &FieldOwner::Class(c.clone()), listed, &record, span)?;
                    }
                    _ => unreachable!("the arm admits these two"),
                }
                self.json_key = outer;
                self.convert(RValue::Use(record), table, Repr::F64, &Ty::Unknown, Repr::F64).0
            }
            Ty::Sum(_) | Ty::Union(_) => {
                let (rv, _, _) = self.dispatch_members(v, ty, Ty::Unknown, Repr::F64, span, |b, value, member| {
                    let plain = b.json_plain(w, value, &member, Repr::F64, span)?;
                    Ok((RValue::Use(plain), Ty::Unknown, Repr::F64))
                })?;
                rv
            }
            // A string goes into the tree as the string it is, under a tag,
            // so the tree holds a reference to it as it does to a `Map`: read
            // borrowed out of a field inside the walk an order's list makes,
            // it was let go of once more than it was taken.
            _ => {
                let kept = self.into_temp(RValue::Use(v), ty.clone(), repr);
                self.convert(RValue::Use(kept), ty.clone(), repr, &Ty::Unknown, Repr::F64).0
            }
        };
        Ok(self.into_temp(plain, Ty::Unknown, Repr::F64))
    }

    /// The function that makes one recursive type plain, keeping the path of
    /// what it has open as the writer for one does.
    /// The fields of a layout or a class written into the record a replacer
    /// is handed, in the order given, a field the replacer answers
    /// `undefined` for left out.
    fn json_plain_fields(
        &mut self,
        w: &Operand,
        base: LocalId,
        owner: &FieldOwner,
        fields: Vec<(u32, crate::infer::Field)>,
        record: &Operand,
        span: Span,
    ) -> R<()> {
        for (index, field) in fields {
            if super::json::json_field_unwritten(&field.ty) { continue; }
            let held = self.borrow_temp(RValue::Load(Place::Field { base, index, owner: owner.clone() }), field.ty.clone(), field.repr, base);
            self.json_key = JsonKey::Name(field.name.clone());
            let plain = self.json_plain(w, held, &field.ty, field.repr, span)?;
            let present = self.into_temp(RValue::Binary(BinOp::Ne, plain.clone(), Operand::Const(Const::Undef)), Ty::Bool, Repr::Int);
            let (set, next) = (self.fresh(), self.fresh());
            self.terminate(Term::If { cond: present, then: set, else_: next });
            self.start(set);
            let key = Operand::Const(Const::Str(self.intern(&field.name)));
            self.dict_set(record.clone(), key, plain);
            self.terminate(Term::Goto(next));
            self.start(next);
        }
        Ok(())
    }

    fn json_plainer(&mut self, ty: &Ty, span: Span) -> R<String> {
        if let Some(name) = self.json_plainers.get(ty) { return Ok(name.clone()); }
        let name = format!("ts.json.plain.{}", self.json_plainers.len());
        self.json_plainers.insert(ty.clone(), name.clone());
        let saved = self.swap_out();
        self.body = Body::new(name.clone(), (Ty::Unknown, Repr::F64));
        let w = self.body.new_local(Ty::Undef, Repr::F64, None);
        let v = self.body.new_local(ty.clone(), Repr::F64, None);
        let key = self.body.new_local(Ty::Str, Repr::F64, None);
        self.body.params.extend([w, v, key]);
        let entry = self.fresh();
        self.start_entry(entry);
        let outer = (
            std::mem::replace(&mut self.json_tracking, true),
            std::mem::replace(&mut self.json_key, JsonKey::Held(Operand::Copy(Place::Local(key)))),
            self.json_defining.replace(ty.clone()),
        );
        let w = Operand::Copy(Place::Local(w));
        let v = Operand::Copy(Place::Local(v));
        let ctor = match ty {
            Ty::Class(c) => c.rsplit('.').next().unwrap_or(c).to_string(),
            _ => "Object".to_string(),
        };
        let ctor = Operand::Const(Const::Str(self.intern(&ctor)));
        let enter = self.rt_call("ts_json_enter", vec![w.clone(), v.clone(), ctor], Ty::Void, Repr::Int);
        self.emit(StmtKind::Eval(enter));
        let built = self.json_plain(&w, v, ty, Repr::F64, span);
        if let Ok(plain) = &built {
            let leave = self.rt_call("ts_json_leave", vec![w], Ty::Void, Repr::Int);
            self.emit(StmtKind::Eval(leave));
            self.terminate(Term::Return(Some(plain.clone())));
        }
        (self.json_tracking, self.json_key, self.json_defining) = outer;
        let body = std::mem::replace(&mut self.body, Body::new(String::new(), (Ty::Void, Repr::Int)));
        self.swap_in(saved);
        built?;
        self.extra.push(body);
        Ok(name)
    }

    /// The document an allowlist replacer decides: the value made plain and
    /// walked keeping only the property names the allowlist names. Answers
    /// `false` when the top-level value has no JSON representation (`undefined`).
    pub(in crate::build) fn json_replaced_allowlist(
        &mut self,
        w: &Operand,
        (v, ty, repr): (Operand, &Ty, Repr),
        (r_op, r_ty, r_repr): (Operand, Ty, Repr),
        span: Span,
    ) -> R<Operand> {
        let plain = self.json_plain(w, v, ty, repr, span)?;
        let names = self.json_allowlist_op(r_op, r_ty, r_repr, span)?;
        let here = self.into_temp(
            RValue::Binary(BinOp::Ne, plain.clone(), Operand::Const(Const::Undef)),
            Ty::Bool,
            Repr::Int,
        );
        let (write, after) = (self.fresh(), self.fresh());
        self.terminate(Term::If { cond: here.clone(), then: write, else_: after });
        self.start(write);
        let walk = self.json_walk(true)?;
        let call = self.user_call(walk, vec![w.clone(), plain, names], Ty::Void, Repr::Int);
        self.emit(StmtKind::Eval(call));
        self.terminate(Term::Goto(after));
        self.start(after);
        Ok(here)
    }

    /// The document a function replacer decides: the value made plain, the
    /// replacer asked about the document itself under the name `""`, and then
    /// the walk. Answers `false` when the root replacer returned `undefined`.
    pub(in crate::build) fn json_replaced_fn(
        &mut self,
        w: &Operand,
        (v, ty, repr): (Operand, &Ty, Repr),
        (r_op, r_ty, r_repr): (Operand, Ty, Repr),
        span: Span,
    ) -> R<Operand> {
        let plain = self.json_plain(w, v, ty, repr, span)?;
        let signature = crate::api::json::holder_callback();
        let (rv, got, r) = self.convert(RValue::Use(r_op), r_ty, r_repr, &signature, Repr::F64);
        let replacer = self.materialise(rv, got, r);
        let root = Operand::Const(Const::Str(self.intern("")));
        // The value's holder, which the specification makes for the root: an
        // object whose one property, named by the empty string, is the value.
        // It is what a `function` replacer reads as `this` on the first call.
        let table = Ty::Dict(Arc::new(Ty::Unknown));
        let wrapper = self.dict_new(&Ty::Unknown, table.clone());
        let wrapper = self.into_temp(wrapper, table.clone(), Repr::F64);
        self.dict_set(wrapper.clone(), root.clone(), plain.clone());
        let (holder, _, _) = self.convert(RValue::Use(wrapper), table, Repr::F64, &Ty::Unknown, Repr::F64);
        let holder = self.into_temp(holder, Ty::Unknown, Repr::F64);
        let first = self.closure_call(Callee::Closure(replacer.clone()), vec![holder, root, plain], 2, Ty::Unknown, Repr::F64);
        let first = self.into_temp(first, Ty::Unknown, Repr::F64);
        let written = self.temp(Ty::Bool, Repr::Int);
        let here = self.into_temp(RValue::Binary(BinOp::Ne, first.clone(), Operand::Const(Const::Undef)), Ty::Bool, Repr::Int);
        self.emit(StmtKind::Assign(Place::Local(written), RValue::Use(here.clone())));
        let (write, after) = (self.fresh(), self.fresh());
        self.terminate(Term::If { cond: here, then: write, else_: after });
        self.start(write);
        let walk = self.json_walk(false)?;
        let call = self.user_call(walk, vec![w.clone(), first, replacer], Ty::Void, Repr::Int);
        self.emit(StmtKind::Eval(call));
        self.terminate(Term::Goto(after));
        self.start(after);
        Ok(Operand::Copy(Place::Local(written)))
    }

    /// The names an allowlist keeps, as strings: a number in one names the
    /// property its digits spell, and non-string, non-number elements are
    /// ignored per ECMA-262 §25.5.2.
    pub(in crate::build) fn json_allowlist_op(
        &mut self,
        held: Operand,
        ty: Ty,
        repr: Repr,
        span: Span,
    ) -> R<Operand> {
        let names = Ty::Array(Arc::new(Ty::Str));
        let (rv, ty, repr) = match ty.inner() {
            Ty::Tuple(items) => {
                let elem = Ty::Unknown;
                let array = self.tuple_array(&held, &items.clone(), &elem)?;
                (RValue::Use(array), Ty::Array(Arc::new(elem)), Repr::F64)
            }
            _ => (RValue::Use(held), ty, repr),
        };
        let held = self.materialise(rv, ty.clone(), repr);
        let Ty::Array(elem) = ty.inner().clone() else {
            return err(self.file, span, "a `JSON.stringify` allowlist is an array of names");
        };
        if !elem.is_opt() && matches!(elem.inner(), Ty::Str | Ty::StrLit(_) | Ty::StrSet(_)) {
            return Ok(held);
        }
        let Some(base) = held.local() else {
            return err(self.file, span, "this allowlist is not in a local");
        };
        let er = self.elem_r(&elem);
        let out = self.into_temp(
            RValue::Array { elem: Ty::Str, elem_repr: Repr::F64, items: Vec::new(), on_stack: false },
            names,
            Repr::F64,
        );
        self.each_index(&held, |b, index| {
            let item = b.into_temp(
                RValue::Load(Place::Index { base, index: Box::new(index) }),
                (*elem).clone(),
                er,
            );
            b.json_allowlist_push(&out, item, &elem, er, span)
        })?;
        Ok(out)
    }

    fn json_allowlist_push(
        &mut self,
        out: &Operand,
        item: Operand,
        elem: &Ty,
        er: Repr,
        span: Span,
    ) -> R<()> {
        if matches!(elem.inner(), Ty::Null | Ty::Undef | Ty::Void) {
            return Ok(());
        }
        if elem.is_opt() {
            let missing = self.is_nullish(item.clone(), elem);
            let (skip, present) = (self.fresh(), self.fresh());
            self.terminate(Term::If { cond: missing, then: skip, else_: present });
            self.start(present);
            let (unwrapped, ur) = self.payload_of(item, elem, er);
            self.json_allowlist_push(out, unwrapped, elem.inner(), ur, span)?;
            self.terminate(Term::Goto(skip));
            self.start(skip);
            return Ok(());
        }
        match elem.inner() {
            Ty::Str | Ty::StrLit(_) | Ty::StrSet(_) => {
                self.push_array(out, item, &Ty::Str, Repr::F64);
            }
            Ty::Num | Ty::NumSet(_) => {
                let text = self.to_string_op(item, elem, er, span)?;
                self.push_array(out, text, &Ty::Str, Repr::F64);
            }
            Ty::Unknown | Ty::Any => {
                let next = self.fresh();
                if let Some(is_str) = self.narrow_test(&item, &Ty::Unknown, &Ty::Str) {
                    let (as_str, check_num) = (self.fresh(), self.fresh());
                    self.terminate(Term::If { cond: is_str, then: as_str, else_: check_num });
                    self.start(as_str);
                    let s = self.narrowed_slot(RValue::Use(item.clone()), &Ty::Str, Repr::F64)?;
                    self.push_array(out, s, &Ty::Str, Repr::F64);
                    self.terminate(Term::Goto(next));
                    self.start(check_num);
                }
                if let Some(is_num) = self.narrow_test(&item, &Ty::Unknown, &Ty::Num) {
                    let (as_num, skip) = (self.fresh(), self.fresh());
                    self.terminate(Term::If { cond: is_num, then: as_num, else_: skip });
                    self.start(as_num);
                    let n = self.narrowed_slot(RValue::Use(item), &Ty::Num, Repr::F64)?;
                    let text = self.to_string_op(n, &Ty::Num, Repr::F64, span)?;
                    self.push_array(out, text, &Ty::Str, Repr::F64);
                    self.terminate(Term::Goto(next));
                    self.start(skip);
                }
                self.terminate(Term::Goto(next));
                self.start(next);
            }
            Ty::Sum(_) => {
                let missing = self.is_nullish(item.clone(), elem);
                let (skip, present) = (self.fresh(), self.fresh());
                self.terminate(Term::If { cond: missing, then: skip, else_: present });
                self.start(present);
                self.dispatch_members(item, elem.inner(), Ty::Void, Repr::Int, span, |b, val, member| {
                    b.json_allowlist_push(out, val, &member, Repr::F64, span)?;
                    Ok((RValue::Use(Operand::Const(Const::Undef)), Ty::Void, Repr::Int))
                })?;
                self.terminate(Term::Goto(skip));
                self.start(skip);
            }
            _ => {}
        }
        Ok(())
    }

    /// The walk that writes a plain value with a replacer, one function a
    /// program for each of the two forms one takes.
    fn json_walk(&mut self, listed: bool) -> R<String> {
        let name = if listed { "ts.json.listed" } else { "ts.json.replaced" }.to_string();
        if self.json_walks[usize::from(listed)] { return Ok(name); }
        self.json_walks[usize::from(listed)] = true;
        let signature = crate::api::json::holder_callback();
        let third = if listed { Ty::Array(Arc::new(Ty::Str)) } else { signature };
        let saved = self.swap_out();
        self.body = Body::new(name.clone(), (Ty::Void, Repr::Int));
        let w = self.body.new_local(Ty::Undef, Repr::F64, None);
        let value = self.body.new_local(Ty::Unknown, Repr::F64, None);
        let with = self.body.new_local(third, Repr::F64, None);
        self.body.params.extend([w, value, with]);
        let entry = self.fresh();
        self.start_entry(entry);
        let built = self.json_walk_body(&name, listed, w, value, with);
        let body = std::mem::replace(&mut self.body, Body::new(String::new(), (Ty::Void, Repr::Int)));
        self.swap_in(saved);
        built?;
        self.extra.push(body);
        Ok(name)
    }

    fn json_walk_body(&mut self, name: &str, listed: bool, w: LocalId, value: LocalId, with: LocalId) -> R<()> {
        let w = Operand::Copy(Place::Local(w));
        let held = Operand::Copy(Place::Local(value));
        let with = Operand::Copy(Place::Local(with));
        let slots = Ty::Array(Arc::new(Ty::Unknown));
        let table = Ty::Dict(Arc::new(Ty::Unknown));
        let (array, other, record, scalar, done) = (self.fresh(), self.fresh(), self.fresh(), self.fresh(), self.fresh());
        let Some(is_array) = self.narrow_test(&held, &Ty::Unknown, &slots) else {
            return err(self.file, self.span, "this program's `unknown` has no array for a replacer to walk");
        };
        self.terminate(Term::If { cond: is_array, then: array, else_: other });

        // An element the replacer answers `undefined` for is `null`: an array
        // keeps its length whatever is left out of it.
        self.start(array);
        let items = self.rt_call("ts_unknown_array", vec![held.clone()], slots.clone(), Repr::F64);
        let items = self.into_temp(items, slots, Repr::F64);
        let base = items.local().expect("`into_temp` answers a local");
        let open = self.rt_call("ts_json_arr_open", vec![w.clone()], Ty::Void, Repr::Int);
        self.emit(StmtKind::Eval(open));
        self.each_index(&items, |b, index| {
            let item = b.into_temp(RValue::Load(Place::Index { base, index: Box::new(index.clone()) }), Ty::Unknown, Repr::F64);
            let item = if listed { item } else {
                let at = b.rt_call("ts_int_to_str", vec![index], Ty::Str, Repr::F64);
                let at = b.into_temp(at, Ty::Str, Repr::F64);
                let answer = b.closure_call(Callee::Closure(with.clone()), vec![held.clone(), at, item], 2, Ty::Unknown, Repr::F64);
                b.into_temp(answer, Ty::Unknown, Repr::F64)
            };
            let call = b.user_call(name.to_string(), vec![w.clone(), item, with.clone()], Ty::Void, Repr::Int);
            b.emit(StmtKind::Eval(call));
            Ok(())
        })?;
        let close = self.rt_call("ts_json_arr_close", vec![w.clone()], Ty::Void, Repr::Int);
        self.emit(StmtKind::Eval(close));
        self.terminate(Term::Goto(done));

        self.start(other);
        let Some(is_record) = self.narrow_test(&held, &Ty::Unknown, &table) else {
            return err(self.file, self.span, "this program's `unknown` has no record for a replacer to walk");
        };
        self.terminate(Term::If { cond: is_record, then: record, else_: scalar });

        // A property is written under the names the record has, in its order,
        // or under the allowlist's names in the allowlist's order; one the
        // replacer answers `undefined` for is left out, name and all.
        self.start(record);
        let members = self.rt_call("ts_unknown_record", vec![held.clone()], table.clone(), Repr::F64);
        let members = self.into_temp(members, table, Repr::F64);
        let keys = if listed { with.clone() } else {
            let names = Ty::Array(Arc::new(Ty::Str));
            let keys = self.rt_call("ts_record_keys", vec![members.clone()], names.clone(), Repr::F64);
            self.into_temp(keys, names, Repr::F64)
        };
        let key_base = keys.local().expect("a parameter or a temporary");
        let open = self.rt_call("ts_json_obj_open", vec![w.clone()], Ty::Void, Repr::Int);
        self.emit(StmtKind::Eval(open));
        self.each_index(&keys, |b, index| {
            let key = b.into_temp(RValue::Load(Place::Index { base: key_base, index: Box::new(index) }), Ty::Str, Repr::F64);
            let item = b.dict_get(members.clone(), key.clone(), &Ty::Unknown, Ty::Unknown, Repr::F64);
            let item = b.into_temp(item, Ty::Unknown, Repr::F64);
            let item = if listed { item } else {
                let answer = b.closure_call(Callee::Closure(with.clone()), vec![held.clone(), key.clone(), item], 2, Ty::Unknown, Repr::F64);
                b.into_temp(answer, Ty::Unknown, Repr::F64)
            };
            let present = b.into_temp(RValue::Binary(BinOp::Ne, item.clone(), Operand::Const(Const::Undef)), Ty::Bool, Repr::Int);
            let (write, next) = (b.fresh(), b.fresh());
            b.terminate(Term::If { cond: present, then: write, else_: next });
            b.start(write);
            let named = b.rt_call("ts_json_key_str", vec![w.clone(), key], Ty::Void, Repr::Int);
            b.emit(StmtKind::Eval(named));
            let call = b.user_call(name.to_string(), vec![w.clone(), item, with.clone()], Ty::Void, Repr::Int);
            b.emit(StmtKind::Eval(call));
            b.terminate(Term::Goto(next));
            b.start(next);
            Ok(())
        })?;
        let close = self.rt_call("ts_json_obj_close", vec![w.clone()], Ty::Void, Repr::Int);
        self.emit(StmtKind::Eval(close));
        self.terminate(Term::Goto(done));

        // What is left in a box is a `Map` or a `Set` the replacer handed
        // back as it found it, and either is an object with no properties of
        // its own to write.
        self.start(scalar);
        if let Some(boxed) = self.narrow_test(&held, &Ty::Unknown, &Ty::Described) {
            let (empty, plain) = (self.fresh(), self.fresh());
            self.terminate(Term::If { cond: boxed, then: empty, else_: plain });
            self.start(empty);
            for helper in ["ts_json_obj_open", "ts_json_obj_close"] {
                let call = self.rt_call(helper, vec![w.clone()], Ty::Void, Repr::Int);
                self.emit(StmtKind::Eval(call));
            }
            self.terminate(Term::Goto(done));
            self.start(plain);
        }
        let described = self.json_described_writer(self.span)?;
        let call = self.rt_call("ts_json_unknown", vec![w, held, described], Ty::Void, Repr::Int);
        self.emit(StmtKind::Eval(call));
        self.terminate(Term::Goto(done));

        self.start(done);
        self.terminate(Term::Return(None));
        Ok(())
    }
}
