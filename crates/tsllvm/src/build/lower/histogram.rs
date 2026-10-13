//! `perf_hooks.monitorEventLoopDelay(options)`.
//!
//! The options are read where they are written, so the period reaches the
//! runtime as a number and nothing walks an object for it. What the period may
//! be is the runtime's to say, in node's words: it is a value, and the error
//! for a bad one is thrown where node throws it.

use super::super::*;
use super::Cx;

pub fn monitor<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    // The absence an optional number is, which the runtime reads as node's
    // default: the default is in one place, and `resolution: undefined` is it
    // too rather than a type error.
    let want = Ty::Num.opt();
    let mut resolution = Operand::Const(Const::F64(crate::ty::OPT_NUM_UNDEF));
    if let Some(e) = cx.call.arguments.first().and_then(|a| a.as_expression()) {
        let Expression::ObjectExpression(o) = e.without_parentheses() else {
            return err(
                b.file,
                cx.span,
                "`monitorEventLoopDelay` takes its options written out at the call, as \
                 `{ resolution: 10 }`",
            );
        };
        for p in &o.properties {
            let ObjectPropertyKind::ObjectProperty(p) = p else {
                return err(b.file, cx.span, "`monitorEventLoopDelay`'s options are named, not spread");
            };
            let Some(name) = p.key.static_name() else {
                return err(
                    b.file,
                    cx.span,
                    "a `monitorEventLoopDelay` option's name has to be written out",
                );
            };
            match name.as_ref() {
                "resolution" => {
                    let (rv, t, r) = b.expr(&p.value)?;
                    if !t.assignable_to(&want) {
                        return err(
                            b.file,
                            cx.span,
                            format!(
                                "`monitorEventLoopDelay`'s `resolution` is a number, and this is a `{t}`"
                            ),
                        );
                    }
                    let (rv, t, r) = b.convert(rv, t, r, &want, Repr::F64);
                    resolution = b.materialise(rv, t, r);
                }
                // Node 26 has it and it is a different sampler, not a setting
                // of this one: a reading at every turn of the loop in place of
                // a timer, with `resolution` ignored. Reading it as absent
                // would hand back a histogram of something else.
                "samplePerIteration" => {
                    return err(
                        b.file,
                        cx.span,
                        "`monitorEventLoopDelay`'s `samplePerIteration` is not built: it samples \
                         at every turn of the loop in place of a timer, and the timer \
                         `resolution` sets is the sampler this has",
                    );
                }
                other => {
                    return err(
                        b.file,
                        cx.span,
                        format!("`monitorEventLoopDelay` has no `{other}` option; it takes `resolution`"),
                    );
                }
            }
        }
    }
    let rv = b.rt_call("ts_histogram_interval", vec![resolution], Ty::IntervalHistogram, Repr::F64);
    Ok((rv, Ty::IntervalHistogram, Repr::F64))
}
