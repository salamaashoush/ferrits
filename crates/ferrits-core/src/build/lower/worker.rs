//! `postMessage`, whose helper is chosen by what crosses.
//!
//! The type carries what each end sends, so the argument's type here is
//! already the one `src/infer/ports.rs` read off the `message` listener's
//! annotation. What is left is which helper it goes through, and that is a
//! choice rather than a call, which is why this is `Custom` rather than a
//! second line in the table.
//!
//! Three shapes cross. A `number` is eight bytes and always could. A `string`
//! is shared rather than copied: it is immutable, so the second one node's
//! structured clone would have made is one nothing can tell from this, and
//! sharing costs a store instead of a walk. Everything else is **copied**,
//! which is node's own semantics: `postMessage` structured-clones, so a sender
//! that keeps its value sees an unchanged one. The copy is the function the
//! emitter wrote for that layout, which the call names as a constant, and the
//! runtime makes the memo that spans it.

use std::sync::Arc;
use super::super::*;
use super::Cx;

/// How a value of a type travels to another thread.
#[derive(Clone, Copy, PartialEq)]
enum Crossing {
    Num,
    Bool,
    Str,
    Copy,
}

/// Where a value that crosses lands: a worker's port from the thread that
/// started it, a `MessagePort`, or the `workerData` of a worker not yet
/// running.
#[derive(Clone, Copy)]
enum Landing {
    Worker,
    Port,
    Data,
}

/// Which way a value of this type crosses.
///
/// The order matters. `number | null` is a double carrying a payload no
/// arithmetic produces, so it goes the way a number does; `string | null` is
/// the string's own pointer, `null` being a singleton and `undefined` the null
/// pointer.
fn crossing(what: &Ty) -> Option<Crossing> {
    match what {
        Ty::Num | Ty::NumSet(_) => Some(Crossing::Num),
        Ty::Bool | Ty::BoolLit(_) => Some(Crossing::Bool),
        Ty::Opt(inner, _) if inner.is_num() => Some(Crossing::Num),
        Ty::Str | Ty::StrLit(_) | Ty::StrSet(_) => Some(Crossing::Str),
        Ty::Opt(inner, _) if matches!(&**inner, Ty::Str | Ty::StrLit(_) | Ty::StrSet(_)) => Some(Crossing::Str),
        _ if crate::infer::crossable_pointer(what) => Some(Crossing::Copy),
        _ => None,
    }
}

fn helper(how: Crossing, to: Landing) -> &'static str {
    match (to, how) {
        (Landing::Worker, Crossing::Num) => "ts_worker_post",
        (Landing::Worker, Crossing::Bool) => "ts_worker_post_bool",
        (Landing::Worker, Crossing::Str) => "ts_worker_post_str",
        (Landing::Worker, Crossing::Copy) => "ts_worker_post_obj",
        (Landing::Port, Crossing::Num) => "ts_port_post",
        (Landing::Port, Crossing::Bool) => "ts_port_post_bool",
        (Landing::Port, Crossing::Str) => "ts_port_post_str",
        (Landing::Port, Crossing::Copy) => "ts_port_post_obj",
        (Landing::Data, Crossing::Num) => "ts_worker_data_num",
        (Landing::Data, Crossing::Bool) => "ts_worker_data_bool",
        (Landing::Data, Crossing::Str) => "ts_worker_data_str",
        (Landing::Data, Crossing::Copy) => "ts_worker_data_obj",
    }
}

/// A value on its way to another thread: how it crosses, and what its helper
/// is handed after the receiver.
pub struct Crossed {
    how: Crossing,
    args: Vec<Operand>,
}

/// A value evaluated and made ready to cross.
///
/// It is what the sender holds, at the type it holds it: the copy and the
/// element operations that go with it are that type's, and the other end
/// reads it at its own annotation. An `any` is the cell it is, and two kinds
/// of value are widened into one where they are sent, that being the form
/// the far end is handed whatever crossed: a union with no layout in common,
/// and a value the runtime lays out, whose counting operations are the
/// runtime's own and carry no id for the far end to read it by. The copy is
/// made in the runtime rather than here, and the two constants are what it
/// needs to make one: the walk for this layout, which the emitter writes, and
/// the counting pair the far end releases the result with.
pub fn crossed<'a>(b: &mut Builder<'a>, e: &'a Expression<'a>, span: Span) -> R<Crossed> {
    let (rv, ty, r) = b.expr(e)?;
    let laid_out = |t: &Ty| {
        matches!(t, Ty::Shape(_) | Ty::Class(_) | Ty::Tuple(_) | Ty::Union(_) | Ty::Array(_) | Ty::Dict(_) | Ty::Unknown)
    };
    let want = match ty.inner() {
        Ty::Any | Ty::Sum(_) => Ty::Unknown,
        t if crate::infer::crossable_pointer(t) && !laid_out(t) => Ty::Unknown,
        _ => ty.clone(),
    };
    let Some(how) = crossing(&want) else {
        // `crossable` is the one place that decides, so its reason is the one
        // reported.
        let why = crate::infer::crossable(b.a, &want)
            .err()
            .unwrap_or_else(|| format!("a `{}` has no helper", b.a.show(&want)));
        return err(b.file, span, format!("this cannot cross a port: {why}"));
    };
    let vr = if how == Crossing::Bool { Repr::Int } else { Repr::F64 };
    let (rv, ty, r) = b.convert(rv, ty, r, &want, vr);
    let v = b.materialise(rv, ty, r);
    let mut args = vec![v];
    if how == Crossing::Copy {
        args.push(Operand::Const(Const::ElemOps(want.inner().clone())));
        args.push(Operand::Const(Const::CloneOf(want)));
    }
    Ok(Crossed { how, args })
}

pub fn post<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let to = if matches!(cx.recv_ty.inner(), Ty::MessagePort(..)) { Landing::Port } else { Landing::Worker };
    let recv = cx.receiver(b)?;
    let Some(arg) = cx.call.arguments.first().and_then(|a| a.as_expression()) else {
        return err(b.file, cx.span, "`postMessage` needs the message");
    };
    let Crossed { how, args: sent } = crossed(b, arg, cx.span)?;
    let mut args = vec![recv];
    args.extend(sent);
    if how == Crossing::Copy {
        // The transfer list, or a null where the program wrote none. A buffer
        // in it is handed over before the walk starts and filed under itself,
        // so wherever the value reaches it the walk finds the moved buffer and
        // copies nothing.
        args.push(match cx.call.arguments.get(1).and_then(|a| a.as_expression()) {
            Some(e) => {
                let want = Ty::Array(Arc::new(Ty::ArrayBuffer));
                let (rv, ty, r) = b.expr_as(e, &want, Repr::F64)?;
                b.materialise(rv, ty, r)
            }
            None => Operand::Const(Const::Undef),
        });
    } else if cx.call.arguments.len() > 1 {
        return err(
            b.file,
            cx.span,
            "a transfer list moves buffers, and this message carries none: a `number` and \
             a `string` cross without one",
        );
    }
    let rv = b.rt_call(helper(how, to), args, Ty::Void, Repr::Int);
    Ok((rv, Ty::Void, Repr::Int))
}

/// `workerData` on its way to a worker that has no thread yet, by the helper
/// a message of that value would have gone through.
pub fn hand_over<'a>(b: &mut Builder<'a>, worker: Operand, data: Crossed) {
    let mut args = vec![worker];
    args.extend(data.args);
    let rv = b.rt_call(helper(data.how, Landing::Data), args, Ty::Void, Repr::Int);
    b.emit(StmtKind::Eval(rv));
}

/// `workerData` as a worker reads it: the cell the value crossed as, read at
/// what `infer::port_property` says the asking file is handed by the checked
/// read a listener's annotation makes.
pub fn data<'a>(b: &mut Builder<'a>, _recv: Option<(Operand, Ty)>, _span: Span) -> R<(RValue, Ty, Repr)> {
    let Some(want) = crate::infer::port_property(b.a, b.file, "worker_threads", "workerData") else {
        let got = b.rt_call("ts_worker_data", Vec::new(), Ty::Any, Repr::F64);
        return Ok((got, Ty::Any, Repr::F64));
    };
    let got = b.rt_call("ts_worker_data", Vec::new(), Ty::Unknown, Repr::F64);
    Ok(b.convert(got, Ty::Unknown, Repr::F64, &want, b.a.elem_repr(&want)))
}

/// `receiveMessageOnPort(port)`, which takes one message off the port rather
/// than waiting for the loop to deliver it.
///
/// The message is the cell a listener would have been handed, under the
/// `message` field of the record node puts it in.
pub fn receive<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let Some(arg) = cx.call.arguments.first().and_then(|a| a.as_expression()) else {
        return err(b.file, cx.span, "`receiveMessageOnPort` needs a port");
    };
    let (prv, pty, pr) = b.expr(arg)?;
    if !matches!(pty.inner(), Ty::MessagePort(..)) {
        return err(
            b.file,
            cx.span,
            format!(
                "`receiveMessageOnPort` takes a `MessagePort`, and this is a `{}`",
                b.a.show(&pty)
            ),
        );
    }
    let carried = crate::api::sent_to(&pty);
    let Ty::Shape(shape) = cx.ty.inner().clone() else {
        return err(b.file, cx.span, "`receiveMessageOnPort` answers a one-field record");
    };
    let port = b.materialise(prv, pty, pr);

    let out = b.temp(cx.ty.clone(), Repr::F64);
    let some = b.fresh();
    let none = b.fresh();
    let join = b.fresh();
    let has = b.rt_call("ts_port_has_message", vec![port.clone()], Ty::Bool, Repr::Int);
    let has = b.materialise(has, Ty::Bool, Repr::Int);
    b.terminate(Term::If { cond: has, then: some, else_: none });

    b.start(some);
    // The cell a listener would have been handed, read at what the port
    // carries by the checked read a listener's annotation makes.
    let got = b.rt_call("ts_port_receive", vec![port], Ty::Unknown, Repr::F64);
    let (got, ty, r) = b.convert(got, Ty::Unknown, Repr::F64, &carried, b.a.elem_repr(&carried));
    let got = b.materialise(got, ty, r);
    let rec = b.into_temp(
        RValue::Object { shape, fields: vec![got], present: crate::mir::Presence::all(), spread: Vec::new(), on_stack: false },
        Ty::Shape(shape),
        Repr::F64,
    );
    b.emit(StmtKind::Assign(Place::Local(out), RValue::Use(rec)));
    b.terminate(Term::Goto(join));

    b.start(none);
    b.emit(StmtKind::Assign(Place::Local(out), RValue::Use(Operand::Const(Const::Undef))));
    b.terminate(Term::Goto(join));

    b.start(join);
    Ok((RValue::Use(Operand::Copy(Place::Local(out))), cx.ty.clone(), Repr::F64))
}

/// `worker.cpuUsage(prev?)`, returning a `Promise<{ user, system }>`.
pub fn cpu_usage<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let recv = cx.receiver(b)?;
    let zero = Operand::Const(Const::F64(0f64.to_bits()));
    let (user, system) = match cx.call.arguments.first().and_then(|a| a.as_expression()) {
        None => (zero.clone(), zero),
        Some(e) => {
            let (rv, t, r) = b.expr(e)?;
            let o = b.materialise(rv, t.clone(), r);
            let Ty::Shape(i) = t.inner() else {
                return err(
                    b.file,
                    cx.span,
                    format!("`Worker.prototype.cpuUsage` takes a previous reading, and this is a `{t}`"),
                );
            };
            let owner = FieldOwner::Shape(*i);
            let shape = b.a.shapes[*i as usize].clone();
            let Some(base) = o.local() else {
                return err(b.file, cx.span, "`Worker.prototype.cpuUsage` needs its argument in a local");
            };
            let mut read = |name: &str| -> R<Operand> {
                let Some(index) = shape.fields.iter().position(|f| f.name == name) else {
                    return err(
                        b.file,
                        cx.span,
                        format!("a previous `cpuUsage` reading has no `{name}`"),
                    );
                };
                let place = Place::Field { base, index: index as u32, owner: owner.clone() };
                Ok(b.into_temp(RValue::Load(place), Ty::Num, Repr::F64))
            };
            let u = read("user")?;
            let s = read("system")?;
            (u, s)
        }
    };
    let inner = match cx.ty.inner() {
        Ty::Promise(inner) => (**inner).clone(),
        other => other.clone(),
    };
    let ops = Operand::Const(Const::ElemOps(inner));
    let rv = b.rt_call("ts_worker_cpu_usage", vec![recv, user, system, ops], cx.ty.clone(), Repr::F64);
    Ok((rv, cx.ty, Repr::F64))
}

/// `worker.getHeapStatistics()`, returning a `Promise<HeapInfo>`.
pub fn heap_statistics<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let recv = cx.receiver(b)?;
    let inner = match cx.ty.inner() {
        Ty::Promise(inner) => (**inner).clone(),
        other => other.clone(),
    };
    let ops = Operand::Const(Const::ElemOps(inner));
    let rv = b.rt_call("ts_worker_heap_stats", vec![recv, ops], cx.ty.clone(), Repr::F64);
    Ok((rv, cx.ty, Repr::F64))
}

/// `worker_threads.postMessageToThread(threadId, value, transferList?, timeout?)`.
pub fn post_to_thread<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let Some(e0) = cx.call.arguments.first().and_then(|a| a.as_expression()) else {
        return err(b.file, cx.span, "`postMessageToThread` needs a threadId");
    };
    let (id_rv, id_t, id_r) = b.expr_as(e0, &Ty::Num, Repr::F64)?;
    let thread_id = b.materialise(id_rv, id_t, id_r);
    let val = match cx.call.arguments.get(1).and_then(|a| a.as_expression()) {
        Some(e1) => {
            let (vrv, vt, vr) = b.expr(e1)?;
            let _ = b.materialise(vrv, vt, vr);
            Operand::Const(Const::Undef)
        }
        None => Operand::Const(Const::Undef),
    };
    if let Some(e2) = cx.call.arguments.get(2).and_then(|a| a.as_expression()) {
        let (trv, tt, tr) = b.expr(e2)?;
        let _ = b.materialise(trv, tt, tr);
    }
    let timeout = match cx.call.arguments.get(3).and_then(|a| a.as_expression()) {
        Some(e3) => {
            let (rv, t, r) = b.expr_as(e3, &Ty::Num, Repr::F64)?;
            b.materialise(rv, t, r)
        }
        None => Operand::Const(Const::F64((-1.0f64).to_bits())),
    };
    let rv = b.rt_call("ts_worker_post_to_thread", vec![thread_id, val, timeout], cx.ty.clone(), Repr::F64);
    Ok((rv, cx.ty, Repr::F64))
}
