//! `node:dns`'s `lookup`, in both of node's forms.

use std::sync::Arc;
use super::super::*;
use super::Cx;

// The word of flags `ts_dns_lookup` reads, which `runtime/dns.c` names the
// same way. Nothing checks the two against each other, so they change
// together.
const IPV4_FIRST: i64 = 1;
const IPV6_FIRST: i64 = 2;
const ALL: i64 = 4;
const CALLBACK: i64 = 8;
const FAMILY_OPTION: i64 = 16;

/// The call both forms make, and what its promise settles with: the record,
/// or a list of them where `all` was written `true`.
///
/// The host, then the family or the options, each evaluated where it was
/// written. `all`, `verbatim` and `order` are read as the literals the rule
/// in `src/api/dns.rs` held them to, and `family` and `hints` are carried
/// into the call as they stand, which is where node's own checks are made.
fn start<'a>(b: &mut Builder<'a>, cx: &Cx<'a>, form: i64) -> R<(Vec<Operand>, Ty)> {
    let visible = cx.visible.unwrap_or(cx.call.arguments.len());
    let written = |i: usize| {
        cx.call.arguments.get(i).filter(|_| i < visible).and_then(|a| a.as_expression())
    };
    let Some(host) = written(0) else {
        return err(b.file, cx.span, "`lookup` needs a host name");
    };
    let (rv, t, r) = b.expr_as(host, &Ty::Str, Repr::F64)?;
    let host = b.materialise(rv, t, r);

    let zero = Operand::Const(Const::F64(0f64.to_bits()));
    let (mut family, mut hints, mut flags) = (zero.clone(), zero, form);
    // Node reads `verbatim` and then `order`, so the second wins wherever
    // the two were written.
    let (mut verbatim, mut order) = (None, None);
    match written(1).map(|e| (e, e.without_parentheses())) {
        None => {}
        Some((_, Expression::ObjectExpression(o))) => {
            flags |= FAMILY_OPTION;
            for p in &o.properties {
                let ObjectPropertyKind::ObjectProperty(p) = p else {
                    return err(b.file, cx.span, "`lookup`'s options take no spread");
                };
                let Some(name) = p.key.static_name() else {
                    return err(b.file, cx.span, "`lookup`'s options have to be written out here");
                };
                match (name.as_ref(), p.value.without_parentheses()) {
                    ("family", Expression::StringLiteral(s)) => {
                        let n = if s.value.as_str() == "IPv6" { 6f64 } else { 4f64 };
                        family = Operand::Const(Const::F64(n.to_bits()));
                    }
                    ("family", _) => {
                        let (rv, t, r) = b.expr_as(&p.value, &Ty::Num, Repr::F64)?;
                        family = b.materialise(rv, t, r);
                    }
                    ("hints", _) => {
                        let (rv, t, r) = b.expr_as(&p.value, &Ty::Num, Repr::F64)?;
                        hints = b.materialise(rv, t, r);
                    }
                    ("all", Expression::BooleanLiteral(v)) => {
                        flags = if v.value { flags | ALL } else { flags & !ALL };
                    }
                    ("verbatim", Expression::BooleanLiteral(v)) => {
                        verbatim = Some(if v.value { 0 } else { IPV4_FIRST });
                    }
                    ("order", Expression::StringLiteral(s)) => {
                        order = Some(match s.value.as_str() {
                            "ipv4first" => IPV4_FIRST,
                            "ipv6first" => IPV6_FIRST,
                            _ => 0,
                        });
                    }
                    (other, _) => {
                        return err(
                            b.file,
                            cx.span,
                            format!("`lookup`'s `{other}` has to be written out at the call"),
                        );
                    }
                }
            }
        }
        Some((e, _)) if b.node_ty(e.node_id()).is_num() => {
            let (rv, t, r) = b.expr_as(e, &Ty::Num, Repr::F64)?;
            family = b.materialise(rv, t, r);
        }
        Some(_) => {
            return err(
                b.file,
                cx.span,
                "`lookup`'s options have to be written out at the call here, as `{ family: 4 }`",
            );
        }
    }
    flags |= order.or(verbatim).unwrap_or(0);

    let Some(address) = crate::api::record::interned(&b.a.shapes, "LookupAddress") else {
        return err(b.file, cx.span, "`lookup` answers a record this program has interned no shape for");
    };
    let value = if flags & ALL != 0 { Ty::Array(Arc::new(address.clone())) } else { address.clone() };
    let args = vec![
        host,
        family,
        hints,
        Operand::Const(Const::Int(flags)),
        Operand::Const(Const::ElemOps(address)),
    ];
    Ok((args, value))
}

/// `dns/promises`' `lookup(hostname[, family | options])`.
pub fn lookup<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let (args, value) = start(b, &cx, 0)?;
    let ty = Ty::Promise(Arc::new(value));
    let rv = b.rt_call("ts_dns_lookup", args, ty.clone(), Repr::F64);
    Ok((rv, ty, Repr::F64))
}

/// `dns.lookup(hostname[, family | options], callback)`: the promise form
/// with the callback as its reaction.
///
/// Handed `(err, address, family)`, the record's two fields rather than the
/// record, or `(err, addresses)` where every address was asked for. The
/// callback is evaluated ahead of the call, as an argument is: the call
/// throws for a family or hints node refuses.
pub fn lookup_callback<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let last = cx.call.arguments.len().saturating_sub(1);
    let Some(cb) = cx.call.arguments.last().and_then(|a| a.as_expression()) else {
        return err(b.file, cx.span, "`lookup` needs a callback");
    };
    let (args, value) = start(b, &cx.upto(last), CALLBACK)?;
    let fields: &'static [&'static str] =
        if matches!(value, Ty::Array(_)) { &[] } else { &["address", "family"] };
    // As the shape it is called at, so a callback declaring fewer parameters
    // than it is handed is one the call may make on every target.
    let slot = Ty::Fn(Arc::new(b.callback_shape(&value, fields, cx.span)?));
    let (rv, t, r) = b.expr_as(cb, &slot, Repr::F64)?;
    let callback = b.materialise(rv, t.clone(), r);
    let ty = Ty::Promise(Arc::new(value.clone()));
    let rv = b.rt_call("ts_dns_lookup", args, ty.clone(), Repr::F64);
    let promise = b.materialise(rv, ty, Repr::F64);
    b.callback_reaction_over(promise, &value, fields, (RValue::Use(callback), t, r), cx.span)?;
    Ok((RValue::Use(Operand::Const(Const::Undef)), Ty::Void, Repr::Int))
}
