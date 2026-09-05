//! `Record<string, T>` and `{ [k: string]: T }`, which are an object to the
//! program and the runtime's hash table underneath.
//!
//! Everything here reads or writes through the same helpers a `Map` does. What
//! differs is the surface: a record is indexed and enumerated the way an
//! object is, and has no `get` for a key called `get` to collide with.

use super::super::*;

impl<'a> Builder<'a> {
    /// A fresh empty record. Its keys are always strings, so the table is
    /// built for the string side of the hash.
    pub(in crate::build) fn dict_new(&mut self, vty: &Ty, ty: Ty) -> RValue {
        self.rt_call(
            "ts_map_new",
            vec![
                Operand::Const(Const::Int(1)),
                Operand::Const(Const::Undef),
                elem_ops_operand(vty),
            ],
            ty,
            Repr::F64,
        )
    }

    /// `d[k]`, which answers the value or `undefined`.
    pub(in crate::build) fn dict_get(
        &mut self,
        recv: Operand,
        key: Operand,
        vty: &Ty,
        ty: Ty,
        repr: Repr,
    ) -> RValue {
        let (kn, ks) = (Operand::Const(Const::F64(0)), key);
        self.map_read(recv, kn, ks, vty, ty, repr)
    }

    /// `d[k] = v`.
    pub(in crate::build) fn dict_set(
        &mut self,
        recv: Operand,
        key: Operand,
        value: Operand,
        vty: &Ty,
    ) {
        let (kn, ks) = (Operand::Const(Const::F64(0)), key);
        self.map_store(recv, kn, ks, vty, Some(value));
    }

    /// `{ a: 1, b: 2 }` where a record is what is wanted.
    ///
    /// The literal's own layout is never built: the keys go straight into the
    /// table, so a record written out in full costs the same as one filled a
    /// key at a time.
    pub(in crate::build) fn dict_lit(
        &mut self,
        o: &'a ObjectExpression<'a>,
        vty: &Ty,
        ty: Ty,
    ) -> R<(RValue, Ty, Repr)> {
        let rv = self.dict_new(vty, ty.clone());
        let d = self.into_temp(rv, ty.clone(), Repr::F64);
        for p in &o.properties {
            // `{ ...a, b: 1 }`: a spread is every entry of the source written
            // in, and a later property of the same name replaces one a spread
            // put there, which is the order this loop already walks.
            let ObjectPropertyKind::ObjectProperty(prop) = p else {
                let ObjectPropertyKind::SpreadProperty(sp) = p else { continue };
                let (rv, st, sr) = self.expr(&sp.argument)?;
                if !matches!(st.inner(), Ty::Dict(_)) {
                    return err(
                        self.file,
                        sp.span,
                        format!("spreading `{st}` into a record needs a record"),
                    );
                }
                let src = self.materialise(rv, st, sr);
                let call = self.rt_call(
                    "ts_map_extend",
                    vec![d.clone(), src],
                    Ty::Void,
                    Repr::Int,
                );
                self.emit(StmtKind::Eval(call));
                continue;
            };
            let Some(name) = crate::infer::prop_name(&prop.key) else {
                return err(self.file, prop.span, "a record's key has to be a literal here");
            };
            let i = self.intern(&name);
            let (rv, t, r) = self.expr_as(&prop.value, vty, Repr::F64)?;
            let v = self.materialise(rv, t, r);
            self.dict_set(d.clone(), Operand::Const(Const::Str(i)), v, vty);
        }
        Ok((RValue::Use(d), ty, Repr::F64))
    }
}
