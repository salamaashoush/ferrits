//! The `Response` initialiser, whose fields are read at the call rather than
//! laid out as an object.

use super::super::*;

impl<'a> Builder<'a> {
    /// A boolean field of an options object written out at the call site.
    ///
    /// Every one of these in the standard is a small record of flags, and the
    /// call always writes it as a literal, so reading it here rather than
    /// building an object costs nothing at run time and hands the runtime the
    /// flags it actually wants. Anything else is refused: an options object
    /// computed elsewhere would have to be laid out and read at run time, and
    /// silently ignoring it is how a `fatal` decoder stops being fatal.
    /// `{ status, headers }` at the call site, applied to the response.
    ///
    /// The names were read by `infer.rs` and are read again here rather than
    /// carried, because the two halves of a member are meant to be able to
    /// disagree about nothing: what this walks is the same literal. The values
    /// are ordinary expressions, so a status computed at run time works and a
    /// misspelled option still cannot.
    pub(in crate::build) fn response_init(&mut self, res: &Operand, init: &'a Expression<'a>) -> R<()> {
        let Expression::ObjectExpression(o) = init else { return Ok(()) };
        for p in &o.properties {
            let ObjectPropertyKind::ObjectProperty(p) = p else { continue };
            let Some(name) = p.key.static_name() else { continue };
            match name.as_ref() {
                "status" => {
                    let (rv, ty, repr) = self.expr(&p.value)?;
                    let v = self.convert(rv, ty, repr, &Ty::Num, Repr::F64);
                    let v = self.materialise(v.0, Ty::Num, Repr::F64);
                    let call =
                        self.rt_call("ts_msg_set_status", vec![res.clone(), v], Ty::Void, Repr::Int);
                    self.emit(StmtKind::Eval(call));
                }
                "headers" => self.response_init_headers(res, &p.value)?,
                _ => {}
            }
        }
        Ok(())
    }

    /// The header set of an init, as one `set` per name. That is the same
    /// call `response.headers.set` makes, so there is one place the ownership
    /// of a header's bytes is decided rather than two.
    fn response_init_headers(&mut self, res: &Operand, init: &'a Expression<'a>) -> R<()> {
        let Expression::ObjectExpression(o) = init else { return Ok(()) };
        if o.properties.is_empty() {
            return Ok(());
        }
        let rv = self.rt_call("ts_msg_headers", vec![res.clone()], Ty::Headers, Repr::F64);
        let hs = self.into_temp(rv, Ty::Headers, Repr::F64);
        for p in &o.properties {
            let ObjectPropertyKind::ObjectProperty(p) = p else { continue };
            let Some(name) = p.key.static_name() else { continue };
            let key = Operand::Const(Const::Str(self.intern(&name)));
            let (rv, ty, repr) = self.expr(&p.value)?;
            let v = self.materialise(rv, ty, repr);
            let call = self.rt_call(
                "ts_headers_set",
                vec![hs.clone(), key, v],
                Ty::Void,
                Repr::Int,
            );
            self.emit(StmtKind::Eval(call));
        }
        Ok(())
    }
}
