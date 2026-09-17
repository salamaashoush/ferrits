//! `Date`.

use super::super::*;
use super::Cx;


/// `Date.now`, which is the clock rather than an instant, so it answers a
/// number and never allocates one.
pub fn now<'a>(b: &mut Builder<'a>, _cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let rv = b.rt_call("ts_now_ms", vec![], Ty::Num, Repr::Int);
    Ok((rv, Ty::Num, Repr::Int))
}

/// `toString`, which is the date, the clock and the zone by name.
pub fn to_string<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let recv = cx.receiver(b)?;
    Ok((b.date_zone_string(recv, "ts_intl_zone_date_string"), Ty::Str, Repr::F64))
}

pub fn to_time_string<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let recv = cx.receiver(b)?;
    Ok((b.date_zone_string(recv, "ts_intl_zone_time_string"), Ty::Str, Repr::F64))
}

impl<'a> Builder<'a> {
    /// A spelling that ends in the zone's name, which node writes in English
    /// whatever the machine's locale is: that is the one locale whose zone
    /// names the program's ICU data then has to carry.
    pub(in crate::build) fn date_zone_string(&mut self, date: Operand, helper: &'static str) -> RValue {
        self.icu.saw("en-US");
        self.rt_call(helper, vec![date], Ty::Str, Repr::F64)
    }

    /// The instant one constructor argument names. A number is one already, a
    /// string is what `Date.parse` reads and a date is copied, so the choice is
    /// the type's and only a union of them is left to a tag.
    pub(in crate::build) fn date_instant(&mut self, v: Operand, t: &Ty, r: Repr, span: Span) -> R<Operand> {
        match t {
            Ty::Num | Ty::NumSet(_) => Ok(if r == Repr::F64 { v } else { self.to_f64(v) }),
            Ty::Str | Ty::StrLit(_) | Ty::StrSet(_) => {
                let rv = self.rt_call("ts_date_parse", vec![v], Ty::Num, Repr::F64);
                Ok(self.into_temp(rv, Ty::Num, Repr::F64))
            }
            Ty::Date => {
                let rv = self.rt_call("ts_date_time", vec![v], Ty::Num, Repr::F64);
                Ok(self.into_temp(rv, Ty::Num, Repr::F64))
            }
            Ty::Sum(_) if self.a.date_value(t) => {
                let members = self.a.tagged_members(t).unwrap_or_default();
                let out = self.temp(Ty::Num, Repr::F64);
                let tag = self.into_temp(RValue::SumTag(v.clone()), Ty::Num, Repr::Int);
                let join = self.fresh();
                let mut arms: Vec<(Const, BlockId)> = Vec::new();
                let mut plan: Vec<(BlockId, Ty)> = Vec::new();
                for m in &members {
                    let Some((_, slot)) = self.a.slot_of(t, m) else { continue };
                    let b = self.fresh();
                    arms.push((Const::Int(i64::from(slot)), b));
                    plan.push((b, m.clone()));
                }
                let default = self.fresh();
                self.terminate(Term::Switch { scrutinee: tag, arms, default });
                for (b, m) in plan {
                    self.start(b);
                    let inner = self.into_temp(self.sum_get(t, &m, v.clone()), m.clone(), Repr::F64);
                    let ms = self.date_instant(inner, &m, Repr::F64, span)?;
                    self.emit(StmtKind::Assign(Place::Local(out), RValue::Use(ms)));
                    self.terminate(Term::Goto(join));
                }
                self.start(default);
                self.emit(StmtKind::Assign(Place::Local(out), RValue::Use(Operand::Const(Const::F64(f64::NAN.to_bits())))));
                self.terminate(Term::Goto(join));
                self.start(join);
                Ok(Operand::Copy(Place::Local(out)))
            }
            _ => err(self.file, span, "`new Date` takes a number, a string or a date"),
        }
    }
}
