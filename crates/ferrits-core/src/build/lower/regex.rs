//! Calls that go to a compiled pattern's matcher.
//!
//! The matcher is a function the emitter writes for each pattern; see
//! `src/regex/emit.rs`. What is here is the call to it, and the loop for the
//! one operation the runtime cannot do on its own: a replacement whose
//! replacer is a function, which has to call back into the program.

use super::super::*;

/// The matcher argument a pattern written down does not use.
fn null_rx() -> Operand {
    Operand::Const(Const::Undef)
}

/// Each group's name in group order, NUL-separated, with an empty name for a
/// group that has none. `undefined` where the pattern declared no names at all,
/// which is what makes `.groups` `undefined` rather than an empty record.
fn names_blob(re: &crate::regex::Regex) -> Option<String> {
    if re.names.is_empty() {
        return None;
    }
    let mut out = String::new();
    for g in 0..=re.groups {
        let name = re.names.iter().find(|(_, i)| *i == g).map(|(n, _)| n.as_str()).unwrap_or("");
        out.push_str(name);
        out.push('\0');
    }
    Some(out)
}

impl<'a> Builder<'a> {
    /// A string member given a pattern that arrived as a string.
    ///
    /// The same helpers the compiled path uses, driven through the object
    /// instead of an emitted function. What is not here is what cannot be
    /// typed without knowing the pattern: `match` answers an array or an exec
    /// result depending on the `g` flag, and a replacement function takes one
    /// argument per group, neither of which is known until the pattern is
    /// built. Those say so rather than guessing.
    fn dynamic_regex_method(
        &mut self,
        recv: &Operand,
        prop: &str,
        c: &'a CallExpression<'a>,
        first: &'a Expression<'a>,
        ty: Ty,
        repr: Repr,
        span: Span,
    ) -> R<Option<(RValue, Ty, Repr)>> {
        let (prv, pt, pr) = self.expr(first)?;
        let rx = self.materialise(prv, pt, pr);
        let fnref = Operand::Const(Const::Undef);
        match prop {
            "search" => {
                let rv = self.rt_call(
                    "ts_re_search",
                    vec![recv.clone(), fnref, rx],
                    ty.clone(),
                    repr,
                );
                Ok(Some((rv, ty, repr)))
            }
            "split" => {
                self.runtime_array(&Ty::Str, "split", span)?;
                let rv =
                    self.rt_call("ts_re_split", vec![recv.clone(), fnref, rx], ty.clone(), repr);
                Ok(Some((rv, ty, repr)))
            }
            "matchAll" => {
                self.runtime_array(&Ty::MatchResult, "matchAll", span)?;
                let rv = self.rt_call(
                    "ts_re_match_iter",
                    vec![
                        recv.clone(),
                        fnref,
                        rx,
                        Operand::Const(Const::Int(0)),
                        Operand::Const(Const::Undef),
                    ],
                    ty.clone(),
                    repr,
                );
                Ok(Some((rv, ty, repr)))
            }
            "replace" | "replaceAll" => {
                let Some(rep) = c.arguments.get(1).and_then(|a| a.as_expression()) else {
                    return err(self.file, span, format!("`{prop}` needs a replacement"));
                };
                let rt = self.node_ty_opt(rep.node_id()).unwrap_or(Ty::Str);
                // `replaceAll` is every match whatever the pattern says; for
                // `replace` it is what the pattern's own `g` flag says, which
                // only the object knows.
                let global = if prop == "replaceAll" {
                    Operand::Const(Const::Bool(true))
                } else {
                    self.into_temp(
                        self.rt_call_args("ts_regexp_global", vec![rx.clone()]),
                        Ty::Bool,
                        Repr::Int,
                    )
                };
                if let Ty::Fn(f) = rt.inner() {
                    // The match, then `any`s, each a word: the entry the
                    // runtime calls through has that shape whatever the
                    // function declared.
                    let n = f.params.len().max(1);
                    let mut params = vec![Ty::Str];
                    params.extend(std::iter::repeat_n(Ty::Any, n - 1));
                    let want = Ty::Fn(std::sync::Arc::new(crate::ty::FnTy::new(params, Ty::Str)));
                    let (rv, t, r) = self.expr_as(rep, &want, Repr::F64)?;
                    let callback = self.materialise(rv, t, r);
                    let rv = self.rt_call(
                        "ts_re_replace_dyn_fn",
                        vec![recv.clone(), rx, callback, Operand::Const(Const::Int(n as i64)), global],
                        Ty::Str,
                        Repr::F64,
                    );
                    return Ok(Some((rv, Ty::Str, Repr::F64)));
                }
                let (rv, t, r) = self.expr_as(rep, &Ty::Str, Repr::F64)?;
                let with = self.materialise(rv, t, r);
                let rv = self.rt_call(
                    "ts_re_replace",
                    vec![recv.clone(), fnref, rx, Operand::Const(Const::Int(0)), with, global, Operand::Const(Const::Undef)],
                    Ty::Str,
                    Repr::F64,
                );
                Ok(Some((rv, Ty::Str, Repr::F64)))
            }
            "match" => {
                self.runtime_array(&Ty::Str, "match", span)?;
                let rv = self.rt_call("ts_re_match_dyn", vec![recv.clone(), rx], ty.clone(), repr);
                Ok(Some((rv, ty, repr)))
            }
            _ => unreachable!("the string members a pattern is handed to"),
        }
    }

    /// One of a written-down pattern's accessors, folded.
    ///
    /// `src/regex/mod.rs` says which names are here and what each reads, so
    /// this and the checker's arm for the same read are one list. What comes
    /// back is a constant: the pattern and its flags are both known where the
    /// pattern is written, and a compiled pattern has no object to read them
    /// off at run time.
    pub(in crate::build) fn regex_prop(
        &mut self,
        i: u32,
        prop: &str,
    ) -> Option<(RValue, Ty, Repr)> {
        let a = crate::regex::accessor(prop)?;
        let re = &self.a.regexes[i as usize];
        let (text, flag) = match a {
            crate::regex::Accessor::Source => (Some(re.source.clone()), None),
            crate::regex::Accessor::FlagText => (Some(re.flags.text()), None),
            crate::regex::Accessor::Flag(f) => (None, Some(f(&re.flags))),
            crate::regex::Accessor::Zero => {
                return Some((
                    RValue::Use(Operand::Const(Const::Int(0))),
                    Ty::Num,
                    Repr::Int,
                ))
            }
        };
        if let Some(t) = text {
            let s = self.intern(&t);
            return Some((RValue::Use(Operand::Const(Const::Str(s))), Ty::Str, Repr::Int));
        }
        let v = flag?;
        Some((RValue::Use(Operand::Const(Const::Bool(v))), Ty::Bool, Repr::Int))
    }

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
                    let re = &self.a.regexes[i as usize];
                    let n = re.groups;
                    let ngroups_arg = i64::from(n) | if re.flags.has_indices { 1 << 30 } else { 0 };
                    self.runtime_array(&Ty::Str.opt(), "exec", span)?;
                    let names = self.names_operand(i);
                    let rv = self.rt_call(
                        "ts_re_exec",
                        vec![
                            subject,
                            fnref,
                            null_rx(),
                            Operand::Const(Const::Int(ngroups_arg)),
                            names,
                        ],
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
        if !matches!(prop, "replace" | "replaceAll" | "split" | "match" | "matchAll" | "search") {
            return Ok(None);
        }
        // The matcher, as the pair every helper takes: a pattern written down is
        // the function the emitter wrote for it, and one that arrived as a
        // string is the object the runtime parsed. Exactly one is set.
        let object = self
            .a
            .ty
            .get(&first.node_id())
            .is_some_and(|t| *t.inner() == Ty::RegExp);
        let known = self.known_pattern(first).filter(|i| !self.a.regexes[*i as usize].flags.sticky);
        if object && known.is_none() {
            return self.dynamic_regex_method(recv, prop, c, first, ty, repr, span);
        }
        let Some(i) = self.known_pattern(first) else { return Ok(None) };
        // The object's own pattern, matched by its matcher. What the object
        // keeps is `lastIndex`, which a global operation leaves at zero.
        if object && self.a.regexes[i as usize].flags.global {
            let (prv, pt, pr) = self.expr(first)?;
            let rx = self.materialise(prv, pt, pr);
            let zero = Operand::Const(Const::F64(0f64.to_bits()));
            let call = self.rt_call("ts_regexp_set_last_index", vec![rx, zero], Ty::Void, Repr::Int);
            self.emit(StmtKind::Eval(call));
        }
        let re = self.a.regexes[i as usize].clone();
        let fnref = self.matcher(i);
        let rx = null_rx();
        let global = re.flags.global || prop == "replaceAll";
        Ok(Some(match prop {
            "search" => {
                let rv = self.rt_call("ts_re_search", vec![recv.clone(), fnref, rx], ty.clone(), repr);
                (rv, ty, repr)
            }
            "split" => {
                self.runtime_array(&Ty::Str, "split", span)?;
                let rv = self.rt_call("ts_re_split", vec![recv.clone(), fnref, rx], ty.clone(), repr);
                (rv, ty, repr)
            }
            "matchAll" => {
                self.runtime_array(&Ty::MatchResult, "matchAll", span)?;
                let names = self.names_operand(i);
                let ngroups_arg = i64::from(re.groups) | if re.flags.has_indices { 1 << 30 } else { 0 };
                let rv = self.rt_call(
                    "ts_re_match_iter",
                    vec![
                        recv.clone(),
                        fnref,
                        rx,
                        Operand::Const(Const::Int(ngroups_arg)),
                        names,
                    ],
                    ty.clone(),
                    repr,
                );
                (rv, ty, repr)
            }
            "match" => {
                self.runtime_array(&Ty::Str, "match", span)?;
                let rv = if re.flags.global {
                    self.rt_call("ts_re_match_all", vec![recv.clone(), fnref, rx], ty.clone(), repr)
                } else {
                    {
                        let names = self.names_operand(i);
                        let ngroups_arg = i64::from(re.groups) | if re.flags.has_indices { 1 << 30 } else { 0 };
                        self.rt_call(
                            "ts_re_exec",
                            vec![
                                recv.clone(),
                                fnref,
                                rx,
                                Operand::Const(Const::Int(ngroups_arg)),
                                names,
                            ],
                            ty.clone(),
                            repr,
                        )
                    }
                };
                (rv, ty, repr)
            }
            _ => {
                let Some(rep) = c.arguments.get(1).and_then(|a| a.as_expression()) else {
                    return err(self.file, span, format!("`{prop}` needs a replacement"));
                };
                let rt = self.node_ty_opt(rep.node_id()).unwrap_or(Ty::Str);
                if matches!(rt.inner(), Ty::Fn(_)) {
                    if re.groups > 16 {
                        return err(
                            self.file,
                            span,
                            "a replacement function is called with one argument per group, \
                             and more than sixteen groups is not built yet",
                        );
                    }
                    let (crv, ct, cr) = self.expr(rep)?;
                    let f = self.materialise(crv, ct, cr);
                    let rv = self.rt_call(
                        "ts_re_replace_fn",
                        vec![
                            recv.clone(),
                            fnref,
                            rx,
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
                    let names = self.names_operand(i);
                    let rv = self.rt_call(
                        "ts_re_replace",
                        vec![
                            recv.clone(),
                            fnref,
                            rx,
                            Operand::Const(Const::Int(i64::from(re.groups))),
                            with,
                            Operand::Const(Const::Bool(global)),
                            names,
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
    /// The names constant for a pattern, or `undefined` where it declared none.
    pub(in crate::build) fn names_operand(&mut self, i: u32) -> Operand {
        let re = self.a.regexes[i as usize].clone();
        match names_blob(&re) {
            None => Operand::Const(Const::Undef),
            Some(b) => {
                let s = self.intern(&b);
                Operand::Const(Const::Str(s))
            }
        }
    }

    pub(in crate::build) fn matcher(&mut self, i: u32) -> Operand {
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

    /// The pattern an expression is or holds, where it was written down: a
    /// pattern itself, or a `const` bound to an object over one.
    pub(in crate::build) fn known_pattern(&self, e: &Expression<'a>) -> Option<u32> {
        if let Some(i) = self.regex_at(e) {
            return Some(i);
        }
        let Expression::Identifier(id) = e else { return None };
        let sym = self.sym_of_ref(id)?;
        self.a.regex_object_of.get(&sym).copied()
    }
}
