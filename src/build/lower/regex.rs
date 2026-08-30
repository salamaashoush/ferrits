//! Calls that go to a compiled pattern's matcher.
//!
//! The matcher is a function the emitter writes for each pattern; see
//! `src/regex/emit.rs`. What is here is the call to it, and the loop for the
//! one operation the runtime cannot do on its own: a replacement whose
//! replacer is a function, which has to call back into the program.

use super::super::*;

impl<'a> Builder<'a> {
    /// A pattern's own member, or a string member given one.
    pub(in crate::build) fn regex_method(
        &mut self,
        recv: &Operand,
        base: &Ty,
        prop: &str,
        c: &'a CallExpression<'a>,
        ty: Ty,
        repr: Repr,
        span: Span,
    ) -> R<Option<(RValue, Ty, Repr)>> {
        if *base == Ty::Regex {
            let Some(i) = self.regex_of_callee(&c.callee) else {
                return err(self.file, span, "this pattern is not one written down");
            };
            let Some(e) = c.arguments.first().and_then(|a| a.as_expression()) else {
                return err(self.file, span, format!("`{prop}` needs a subject"));
            };
            let (rv, t, r) = self.expr_as(e, &Ty::Str, Repr::F64)?;
            let subject = self.materialise(rv, t, r);
            let fnref = self.matcher(i);
            return Ok(Some(match prop {
                "test" => {
                    // Straight to the matcher's own wrapper rather than
                    // through a helper taking it as a pointer: an indirect
                    // call is one the optimiser cannot see through, and it
                    // costs more than the match.
                    let rv = RValue::Call {
                        func: Callee::Static(format!("ts.re.{i}.test")),
                        args: vec![subject],
                    };
                    (rv, Ty::Bool, Repr::Int)
                }
                "exec" => {
                    let n = self.a.regexes[i as usize].groups;
                    self.runtime_array(&Ty::Str.opt(), "exec", span)?;
                    let rv = self.rt_call(
                        "ts_re_match",
                        vec![subject, fnref, Operand::Const(Const::Int(i64::from(n)))],
                        ty.clone(),
                        repr,
                    );
                    (rv, ty, repr)
                }
                other => return err(self.file, span, format!("`RegExp.{other}` is not built")),
            }));
        }
        if *base != Ty::Str {
            return Ok(None);
        }
        let Some(first) = c.arguments.first().and_then(|a| a.as_expression()) else {
            return Ok(None);
        };
        if !matches!(prop, "replace" | "replaceAll" | "split" | "match" | "search") {
            return Ok(None);
        }
        let Some(i) = self.regex_at(first) else { return Ok(None) };
        let re = self.a.regexes[i as usize].clone();
        let fnref = self.matcher(i);
        let global = re.flags.global || prop == "replaceAll";
        Ok(Some(match prop {
            "search" => {
                let rv = self.rt_call("ts_re_search", vec![recv.clone(), fnref], ty.clone(), repr);
                (rv, ty, repr)
            }
            "split" => {
                self.runtime_array(&Ty::Str, "split", span)?;
                let rv = self.rt_call("ts_re_split", vec![recv.clone(), fnref], ty.clone(), repr);
                (rv, ty, repr)
            }
            "match" => {
                self.runtime_array(&Ty::Str, "match", span)?;
                let rv = if re.flags.global {
                    self.rt_call("ts_re_match_all", vec![recv.clone(), fnref], ty.clone(), repr)
                } else {
                    self.rt_call(
                        "ts_re_match",
                        vec![
                            recv.clone(),
                            fnref,
                            Operand::Const(Const::Int(i64::from(re.groups))),
                        ],
                        ty.clone(),
                        repr,
                    )
                };
                (rv, ty, repr)
            }
            _ => {
                let Some(rep) = c.arguments.get(1).and_then(|a| a.as_expression()) else {
                    return err(self.file, span, format!("`{prop}` needs a replacement"));
                };
                let rt = self.a.ty.get(&rep.node_id()).cloned().unwrap_or(Ty::Str);
                if matches!(rt.inner(), Ty::Fn(_)) {
                    if re.groups > 4 {
                        return err(
                            self.file,
                            span,
                            "a replacement function is called with one argument per group, \
                             and more than four groups is not built yet",
                        );
                    }
                    let (crv, ct, cr) = self.expr(rep)?;
                    let f = self.materialise(crv, ct, cr);
                    let rv = self.rt_call(
                        "ts_re_replace_fn",
                        vec![
                            recv.clone(),
                            fnref,
                            Operand::Const(Const::Int(i64::from(re.groups))),
                            f,
                            Operand::Const(Const::Bool(global)),
                        ],
                        Ty::Str,
                        Repr::F64,
                    );
                    (rv, Ty::Str, Repr::F64)
                } else {
                    let (rv, t, r) = self.expr_as(rep, &Ty::Str, Repr::F64)?;
                    let with = self.materialise(rv, t, r);
                    let rv = self.rt_call(
                        "ts_re_replace",
                        vec![
                            recv.clone(),
                            fnref,
                            Operand::Const(Const::Int(i64::from(re.groups))),
                            with,
                            Operand::Const(Const::Bool(global)),
                        ],
                        Ty::Str,
                        Repr::F64,
                    );
                    (rv, Ty::Str, Repr::F64)
                }
            }
        }))
    }

    /// The matcher for a pattern, as the function pointer a helper is handed.
    fn matcher(&mut self, i: u32) -> Operand {
        Operand::Const(Const::FnRef(format!("ts.re.{i}")))
    }

    /// Which pattern a call's receiver is, where the receiver is one.
    fn regex_of_callee(&self, callee: &Expression<'a>) -> Option<u32> {
        let Expression::StaticMemberExpression(m) = callee else { return None };
        self.regex_at(&m.object)
    }

    /// Which pattern an expression is: a literal is itself, and a `const`
    /// bound to one is what it was bound to.
    pub(in crate::build) fn regex_at(&self, e: &Expression<'a>) -> Option<u32> {
        if let Some(i) = self.a.regex_at.get(&e.node_id()) {
            return Some(*i);
        }
        let Expression::Identifier(id) = e else { return None };
        let sym = self.sym_of_ref(id)?;
        self.a.regex_of.get(&sym).copied()
    }
}
