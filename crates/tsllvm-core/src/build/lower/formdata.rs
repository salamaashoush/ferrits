//! FormData shares tagged values, tuple layouts, and the live iterator driver.
use std::sync::Arc;
use super::super::*;
use super::Cx;

fn argument<'a>(cx: &Cx<'a>, index: usize) -> Option<&'a Expression<'a>> {
    cx.call.arguments.get(index).and_then(|arg| arg.as_expression())
}

pub fn put<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let receiver = cx.receiver(b)?;
    let receiver = b.snapshot(receiver, &cx.recv_ty, cx.recv_repr, true);
    let js = b.graph.unit(b.file).program.source_type.is_javascript();
    let Some(key) = argument(&cx, 0) else {
        if js {
            let refuse = b.rt_call("ts_unknown_opaque", vec![], Ty::Void, Repr::Int);
            b.emit(StmtKind::Eval(refuse));
            b.terminate(Term::Unreachable);
            let after = b.fresh();
            b.start(after);
            return Ok((RValue::Use(Operand::Const(Const::Undef)), Ty::Void, Repr::Int));
        }
        return err(b.file, cx.span, "FormData needs a name");
    };
    let Some(value) = argument(&cx, 1) else {
        if js {
            let refuse = b.rt_call("ts_unknown_opaque", vec![], Ty::Void, Repr::Int);
            b.emit(StmtKind::Eval(refuse));
            b.terminate(Term::Unreachable);
            let after = b.fresh();
            b.start(after);
            return Ok((RValue::Use(Operand::Const(Const::Undef)), Ty::Void, Repr::Int));
        }
        return err(b.file, cx.span, "FormData needs a value");
    };
    // Evaluate every argument before Web IDL conversion can call user code.
    let (rv, key_ty, key_repr) = b.expr(key)?;
    let key = b.materialise(rv, key_ty.clone(), key_repr);
    let key = b.snapshot(key, &key_ty, key_repr, true);
    let (rv, ty, repr) = b.expr(value)?;
    let value = b.materialise(rv, ty.clone(), repr);
    let value = b.snapshot(value, &ty, repr, true);
    let filename = match argument(&cx, 2) {
        Some(expr) => {
            let (rv, ty, repr) = b.expr(expr)?;
            let value = b.materialise(rv, ty.clone(), repr);
            Some((b.snapshot(value, &ty, repr, true), ty, repr))
        }
        None => None,
    };
    let key = b.to_implicit_string(key, &key_ty, key_repr, cx.span)?;
    let key = b.snapshot(key, &Ty::Str, Repr::F64, true);
    let replace = Operand::Const(Const::Bool(cx.name() == "set"));
    let given = Operand::Const(Const::Bool(filename.is_some()));
    let store = |b: &mut Builder<'a>, value: Operand, member: &Ty, repr: Repr| -> R<RValue> {
        let blob = matches!(member.inner(), Ty::Blob | Ty::File);
        let blob_flag = Operand::Const(Const::Bool(blob));
        let check = b.rt_call("ts_formdata_check_value", vec![blob_flag.clone(), given.clone()], Ty::Void, Repr::Int);
        b.emit(StmtKind::Eval(check));
        let value = if blob { value } else { b.to_implicit_string(value, member, repr, cx.span)? };
        let filename = match &filename {
            Some((value, ty, repr)) => b.to_optional_string(value.clone(), ty, *repr, cx.span)?,
            None => Operand::Const(Const::Undef),
        };
        Ok(b.rt_call("ts_formdata_put", vec![receiver.clone(), key.clone(), value,
            blob_flag, filename, replace.clone()], Ty::Void, Repr::Int))
    };
    if ty.inner() == &Ty::Unknown {
        let (test, _, _) = b.instance_value_test(value.clone(), &ty, &Ty::Blob)?;
        let test = b.materialise(test, Ty::Bool, Repr::Int);
        let blob = b.fresh();
        let string = b.fresh();
        let end = b.fresh();
        b.terminate(Term::If { cond: test, then: blob, else_: string });
        b.start(blob);
        let (rv, t, r) = b.adapt_one(RValue::Use(value.clone()), ty.clone(), &Ty::Blob, repr);
        let blob_value = b.materialise(rv, t, r);
        let call = store(b, blob_value, &Ty::Blob, Repr::F64)?;
        b.emit(StmtKind::Eval(call));
        b.terminate(Term::Goto(end));
        b.start(string);
        let call = store(b, value, &ty, repr)?;
        b.emit(StmtKind::Eval(call));
        b.terminate(Term::Goto(end));
        b.start(end);
        return Ok((RValue::Use(Operand::Const(Const::Undef)), Ty::Void, Repr::Int));
    }
    if matches!(ty.inner(), Ty::Sum(_)) {
        return b.dispatch_members(value, ty.inner(), Ty::Void, Repr::Int, cx.span, |b, value, member| {
            Ok((store(b, value, &member, Repr::F64)?, Ty::Void, Repr::Int))
        });
    }
    Ok((store(b, value, &ty, repr)?, Ty::Void, Repr::Int))
}

pub fn query<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let receiver = cx.receiver(b)?;
    let Some(key) = argument(&cx, 0) else { return err(b.file, cx.span, "FormData needs a name"); };
    let impure = b.rest_impure(std::iter::once(Some(key)));
    let receiver = b.snapshot(receiver, &cx.recv_ty, cx.recv_repr, impure);
    let (rv, ty, repr) = b.expr(key)?;
    let key = b.materialise(rv, ty.clone(), repr);
    let key = b.to_implicit_string(key, &ty, repr, cx.span)?;
    let helper = match cx.name() {
        "get" => "ts_formdata_get",
        "getAll" => "ts_formdata_get_all",
        "has" => "ts_formdata_has",
        "delete" => "ts_formdata_delete",
        _ => return err(b.file, cx.span, "unknown FormData entry operation"),
    };
    Ok((b.rt_call(helper, vec![receiver, key], cx.ty.clone(), cx.repr), cx.ty, cx.repr))
}

pub fn iterate<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let receiver = cx.receiver(b)?;
    let Ty::FormData(value) = cx.recv_ty.inner() else { return err(b.file, cx.span, "FormData iterator needs its entry type"); };
    let mode = match cx.name() { "keys" => 0, "values" => 1, _ => 2 };
    b.formdata_iterator(receiver, &Ty::Sum(*value), mode, cx.span)
}

impl<'a> Builder<'a> {
    pub(in crate::build) fn formdata_iterator(&mut self, receiver: Operand, value: &Ty, mode: i64, span: Span) -> R<(RValue, Ty, Repr)> {
        let pair = Ty::tuple(vec![Ty::Str, value.clone()]);
        let elem = match mode { 0 => Ty::Str, 1 => value.clone(), _ => pair.clone() };
        let materializer = if mode == 2 {
            let Some(&shape) = self.a.tuple_shape.get(&vec![Ty::Str, value.clone()]) else { return err(self.file, span, "FormData entry tuple was not registered"); };
            let name = format!("ts.formdata.pair.{shape}");
            if self.lifted.insert(name.clone()) {
                let saved = self.swap_out();
                let saved_unwind_entry = std::mem::take(&mut self.unwind_entry);
                self.body = Body::new(name.clone(), (pair.clone(), Repr::F64));
                self.vars.clear();
                self.loops.clear();
                self.labels.clear();
                self.unwind.clear();
                let key = self.body.new_local(Ty::Str, Repr::F64, Some("key".into()));
                let val = self.body.new_local(value.clone(), Repr::F64, Some("value".into()));
                self.body.params.extend([key, val]);
                let entry = self.fresh();
                self.reachable.clear();
                self.start_entry(entry);
                let tuple = self.into_temp(RValue::Tuple { shape,
                    items: vec![Operand::Copy(Place::Local(key)), Operand::Copy(Place::Local(val))],
                    length: Operand::Const(Const::Int(2)), on_stack: false }, pair, Repr::F64);
                self.terminate(Term::Return(Some(tuple)));
                let body = std::mem::replace(&mut self.body, Body::new(String::new(), (Ty::Void, Repr::Int)));
                self.unwind_entry = saved_unwind_entry;
                self.swap_in(saved);
                self.extra.push(body);
            }
            Operand::Const(Const::FnRef(name))
        } else { Operand::Const(Const::Undef) };
        let ty = Ty::Iter(Arc::new(elem.clone()));
        let rv = self.rt_call("ts_formdata_iter", vec![receiver,
            Operand::Const(Const::Int(mode)), materializer, Operand::Const(Const::ElemOps(elem))], ty.clone(), Repr::F64);
        Ok((rv, ty, Repr::F64))
    }
}

pub fn for_each<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let receiver = cx.receiver(b)?;
    let impure = b.rest_impure(cx.call.arguments.iter().map(|arg| arg.as_expression()));
    let receiver = b.snapshot(receiver, &cx.recv_ty, cx.recv_repr, impure);
    let Ty::FormData(value) = cx.recv_ty.inner() else { return err(b.file, cx.span, "FormData needs its entry type"); };
    let Some(callback) = argument(&cx, 0) else { return err(b.file, cx.span, "forEach needs a callback"); };
    let callback_ty = Ty::Fn(Arc::new(crate::ty::FnTy::new(vec![Ty::Sum(*value), Ty::Str, cx.recv_ty.clone()], Ty::Void)));
    let (rv, ty, repr) = b.expr_as(callback, &callback_ty, Repr::F64)?;
    let callback = b.materialise(rv, ty, repr);
    let (rv, ty, repr) = b.formdata_iterator(receiver.clone(), &Ty::Sum(*value), 2, cx.span)?;
    let iterator = b.materialise(rv, ty, repr);
    let pair = Ty::tuple(vec![Ty::Str, Ty::Sum(*value)]);
    let shape = b.a.tuple_shape[&vec![Ty::Str, Ty::Sum(*value)]];
    let head = b.fresh();
    let body = b.fresh();
    let end = b.fresh();
    b.terminate(Term::Goto(head));
    b.start(head);
    let (slot, done) = b.iterator_step(iterator, &pair);
    b.terminate(Term::If { cond: done, then: end, else_: body });
    b.start(body);
    let tuple = b.into_temp(RValue::Load(Place::Cell(slot)), pair, Repr::F64);
    let Some(base) = tuple.local() else { return err(b.file, cx.span, "FormData entry needs a local"); };
    let key = b.into_temp(RValue::Load(Place::Field { base, index: 0, owner: FieldOwner::Shape(shape) }), Ty::Str, Repr::F64);
    let value = b.into_temp(RValue::Load(Place::Field { base, index: 1, owner: FieldOwner::Shape(shape) }), Ty::Sum(*value), Repr::F64);
    let call = b.closure_call(Callee::Closure(callback), vec![value, key, receiver], 3, Ty::Void, Repr::F64);
    b.emit(StmtKind::Eval(call));
    b.terminate(Term::Goto(head));
    b.start(end);
    Ok((RValue::Use(Operand::Const(Const::Undef)), Ty::Void, Repr::Int))
}
