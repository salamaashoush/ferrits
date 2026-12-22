//! `Proxy.revocable(target, handler)`.

use std::sync::Arc;
use super::super::*;
use super::Cx;

/// Lower `Proxy.revocable(target, handler)` to `{ proxy, revoke }`.
///
/// When `target` is boxed (`unknown`/`any`), wraps it through `ts_proxy_new`
/// with the handler's `get`/`has`/`set` traps; otherwise keeps the concrete
/// target layout just as `new Proxy(target, handler)` does, alongside a
/// callable `revoke()` closure.
pub fn revocable<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let (Some(target_expr), Some(handler_expr)) = (
        cx.call.arguments.first().and_then(|a| a.as_expression()),
        cx.call.arguments.get(1).and_then(|a| a.as_expression()),
    ) else {
        return err(b.file, cx.span, "`Proxy.revocable` expects 2 arguments (target, handler)");
    };
    let Ty::Shape(out_shape) = cx.ty.inner().clone() else {
        return err(b.file, cx.span, "`Proxy.revocable` answers a `{ proxy, revoke }` record");
    };
    let (trv, tty, tr) = b.expr(target_expr)?;
    let target_op = b.materialise(trv, tty.clone(), tr);
    let (hrv, hty, hr) = b.expr(handler_expr)?;
    let handler_op = b.materialise(hrv, hty.clone(), hr);

    let proxy_field_ty = b.a.shapes[out_shape as usize]
        .field("proxy")
        .map(|(_, f)| f.ty.clone())
        .unwrap_or_else(|| tty.clone());
    let needs_proxy = matches!(proxy_field_ty.inner(), Ty::Unknown | Ty::Any);
    let proxy_op = if needs_proxy {
        let trap_op = |this: &mut Builder<'a>, name: &str| -> R<Operand> {
            match hty.inner() {
                Ty::Shape(hs) => {
                    let Some((idx, f)) = this
                        .a
                        .shapes
                        .get(*hs as usize)
                        .and_then(|sh| sh.field(name))
                        .map(|(i, f)| (i, f.clone()))
                    else {
                        return Ok(Operand::Const(Const::Undef));
                    };
                    let Some(base) = handler_op.local() else {
                        return Ok(Operand::Const(Const::Undef));
                    };
                    let load = RValue::Load(Place::Field {
                        base,
                        index: idx as u32,
                        owner: FieldOwner::Shape(*hs),
                    });
                    let val = this.into_temp(load, f.ty.clone(), f.repr);
                    let (brv, bt, br) =
                        this.convert(RValue::Use(val), f.ty, f.repr, &Ty::Unknown, Repr::F64);
                    Ok(this.materialise(brv, bt, br))
                }
                Ty::Iface(hs) => {
                    let Some(held) = this
                        .a
                        .shapes
                        .get(*hs as usize)
                        .and_then(|sh| sh.field(name))
                        .map(|(_, f)| f.ty.clone())
                    else {
                        return Ok(Operand::Const(Const::Undef));
                    };
                    let (mrv, mt, mr) = this.member_value(handler_op.clone(), &hty, name, &held)?;
                    let (brv, bt, br) = this.convert(mrv, mt, mr, &Ty::Unknown, Repr::F64);
                    Ok(this.materialise(brv, bt, br))
                }
                _ => Ok(Operand::Const(Const::Undef)),
            }
        };
        let get_trap = trap_op(b, "get")?;
        let has_trap = trap_op(b, "has")?;
        let set_trap = trap_op(b, "set")?;
        let (tbrv, tbt, tbr) =
            b.convert(RValue::Use(target_op), tty, tr, &Ty::Unknown, Repr::F64);
        let target_boxed = b.materialise(tbrv, tbt, tbr);
        let p = b.rt_call(
            "ts_proxy_new",
            vec![target_boxed, get_trap, has_trap, set_trap],
            Ty::Unknown,
            Repr::F64,
        );
        let (prv, pt, pr) = b.convert(p, Ty::Unknown, Repr::F64, &proxy_field_ty, Repr::F64);
        b.materialise(prv, pt, pr)
    } else {
        let (prv, pt, pr) =
            b.convert(RValue::Use(target_op), tty, tr, &proxy_field_ty, Repr::F64);
        b.materialise(prv, pt, pr)
    };

    // Synthesise a `revoke: () => void` closure.
    let revoke_sig = Arc::new(crate::ty::FnTy::new(vec![], Ty::Void));
    let symbol = "ts.api.Proxy.revoke".to_string();
    if b.lifted.insert(symbol.clone()) {
        let saved = b.swap_out();
        let saved_unwind = std::mem::take(&mut b.unwind);
        let saved_unwind_entry = std::mem::take(&mut b.unwind_entry);
        let env_shape = match b.envs.iter().position(|s| s.is_empty()) {
            Some(i) => i as u32,
            None => {
                b.envs.push(Vec::new());
                (b.envs.len() - 1) as u32
            }
        };
        let (_env, _taken, _count) =
            b.start_adapter_body(&symbol, &revoke_sig, Ty::Undef, Some(env_shape));
        let built = b.finish_adapter_body(
            RValue::Use(Operand::Const(Const::Undef)),
            Ty::Void,
            Repr::Int,
            &Ty::Void,
        );
        b.unwind = saved_unwind;
        b.unwind_entry = saved_unwind_entry;
        b.swap_in(saved);
        b.extra.push(built);
        b.record_fn_meta(&symbol, "revoke", 0, crate::build::FnKind::Plain, None);
    }
    let revoke_rv = b.static_closure(symbol, crate::ty::FunctionKind::NonConstructor);
    let revoke_op = b.into_temp(revoke_rv, Ty::Fn(revoke_sig), Repr::F64);

    // Shape fields are stored in alphabetical order: `proxy`, then `revoke`.
    let obj = RValue::Object {
        shape: out_shape,
        fields: vec![proxy_op, revoke_op],
        present: crate::mir::Presence::all(),
        spread: Vec::new(),
        on_stack: false,
    };
    Ok((obj, cx.ty, Repr::F64))
}
