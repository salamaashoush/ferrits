//! Chain fusion: `a.map(f).filter(g).reduce(h)` as one loop rather than three
//! arrays. What decides whether a chain can fuse, and what a fused step becomes.

use super::*;

impl<'a> Builder<'a> {
    /// One loop for the whole chain.
    ///
    /// Each adapter is a step inside the body rather than a loop of its own,
    /// and a `filter` that rejects jumps to the increment. No intermediate
    /// array is built, so a chain over ten million elements allocates once
    /// instead of three times.
    ///
    /// Each adapter's callback is handed the index within *its own* input,
    /// which is not the source index once a `filter` has dropped something, so
    /// every link past the first carries its own counter.
    pub(in crate::build) fn fused_chain(
        &mut self,
        chain: Chain<'a>,
        ty: Ty,
        repr: Repr,
        span: Span,
    ) -> R<(RValue, Ty, Repr)> {
        let Chain { source, adapters, sink } = chain;
        let (srv, sty, sr) = self.expr(source)?;
        let recv = self.materialise(srv, sty.clone(), sr);
        let Some(base) = recv.local() else {
            return err(self.file, span, "fusing over this expression is not supported yet");
        };
        let Some(src_elem) = sty.inner().clone().into_elem() else {
            return err(self.file, span, "fusing needs an array");
        };
        let src_repr = self.elem_r(&src_elem);

        // Callbacks are evaluated once, before the loop, in source order. One
        // that is built in place has no closure to evaluate, and an arrow
        // expression has nothing observable about evaluating it anyway.
        let mut cbs: Vec<Option<Operand>> = Vec::new();
        for a in &adapters {
            cbs.push(self.callback_value(a.cb())?);
        }
        let sink_cb = match &sink {
            Sink::Reduce { cb, .. } | Sink::ForEach { cb } | Sink::Search { cb, .. } => {
                self.callback_value(cb)?
            }
            Sink::Collect => None,
        };

        // The state the sink accumulates into.
        let out = self.temp(ty.clone(), repr);
        match &sink {
            Sink::Collect => {
                let out_elem = ty.inner().clone().into_elem().unwrap_or(Ty::Num);
                let (size, _) = out_elem.layout(self.elem_r(&out_elem));
                let rv = self.rt_call(
                    "ts_array_new",
                    vec![
                        Operand::Const(Const::Int(size as i64)),
                        Operand::Const(Const::Int(0)),
                        elem_ops_operand(&out_elem),
                    ],
                    ty.clone(),
                    repr,
                );
                self.emit(StmtKind::Assign(Place::Local(out), rv));
            }
            Sink::Reduce { seed, .. } => {
                let (rv, t, r) = self.expr_as(seed, &ty, repr)?;
                let v = self.materialise(rv, t, r);
                self.emit(StmtKind::Assign(Place::Local(out), RValue::Use(v)));
            }
            // A search starts at the answer it gives when nothing matched, so
            // running off the end needs no separate arm.
            Sink::Search { kind, .. } => {
                self.emit(StmtKind::Assign(
                    Place::Local(out),
                    RValue::Use(Operand::Const(kind.miss())),
                ));
            }
            Sink::ForEach { .. } => {}
        }

        // The source index doubles as the first adapter's, because every
        // element reaches it. The rest count for themselves.
        let idx = self.body.new_temp(Ty::Num, Repr::Int);
        self.emit(StmtKind::Assign(
            Place::Local(idx),
            RValue::Use(Operand::Const(Const::Int(0))),
        ));
        let mut counters: Vec<LocalId> = Vec::new();
        for _ in 1..adapters.len() {
            let c = self.body.new_temp(Ty::Num, Repr::Int);
            self.emit(StmtKind::Assign(
                Place::Local(c),
                RValue::Use(Operand::Const(Const::Int(0))),
            ));
            counters.push(c);
        }
        let sink_counter = match &sink {
            Sink::ForEach { .. } | Sink::Search { .. } => {
                let c = self.body.new_temp(Ty::Num, Repr::Int);
                self.emit(StmtKind::Assign(
                    Place::Local(c),
                    RValue::Use(Operand::Const(Const::Int(0))),
                ));
                Some(c)
            }
            _ => None,
        };

        let head = self.fresh();
        let body_b = self.fresh();
        let step = self.fresh();
        let exit = self.fresh();
        self.terminate(Term::Goto(head));

        self.start(head);
        let len = self.into_temp(RValue::Len(recv), Ty::Num, Repr::Int);
        let more = self.into_temp(
            RValue::Binary(BinOp::Lt, Operand::Copy(Place::Local(idx)), len),
            Ty::Bool,
            Repr::Int,
        );
        self.terminate(Term::If { cond: more, then: body_b, else_: exit });

        self.start(body_b);
        let mut val = self.into_temp(
            RValue::Load(Place::Index {
                base,
                index: Box::new(Operand::Copy(Place::Local(idx))),
            }),
            src_elem.clone(),
            src_repr,
        );
        let mut vty = if src_elem.is_num() { Ty::Num } else { src_elem };
        let mut vr = src_repr;

        for (k, a) in adapters.iter().enumerate() {
            let at = match k {
                0 => Operand::Copy(Place::Local(idx)),
                _ => {
                    let c = counters[k - 1];
                    let cur = self.into_temp(
                        RValue::Use(Operand::Copy(Place::Local(c))),
                        Ty::Num,
                        Repr::Int,
                    );
                    self.emit(StmtKind::Assign(
                        Place::Local(c),
                        RValue::Binary(
                            BinOp::Add,
                            Operand::Copy(Place::Local(c)),
                            Operand::Const(Const::Int(1)),
                        ),
                    ));
                    cur
                }
            };
            let feed = [
                (val.clone(), vty.clone(), vr),
                (at.clone(), Ty::Num, Repr::Int),
            ];
            match a {
                Adapter::Map { out: o, .. } => {
                    let (rv, rt, rr) = match cbs[k].clone() {
                        None => self
                            .inline_callback(a.cb(), &feed, o, None)?
                            .expect("a callback with no closure is built in place"),
                        Some(cb) => {
                            let arg = self.coerce(val.clone(), vty.clone(), vr, Repr::F64);
                            let at = self.coerce(at, Ty::Num, Repr::Int, Repr::F64);
                            let rv = self.indirect_call(
                                Callee::Closure(cb),
                                vec![arg, at],
                                o.clone(),
                                Repr::F64,
                            );
                            (rv, o.clone(), Repr::F64)
                        }
                    };
                    val = self.materialise(rv, rt, rr);
                    vty = o.clone();
                    vr = rr;
                }
                Adapter::Filter { .. } => {
                    let rv = match cbs[k].clone() {
                        None => {
                            self.inline_callback(a.cb(), &feed, &Ty::Bool, Some(Repr::Int))?
                                .expect("a callback with no closure is built in place")
                                .0
                        }
                        Some(cb) => {
                            let arg = self.coerce(val.clone(), vty.clone(), vr, Repr::F64);
                            let at = self.coerce(at, Ty::Num, Repr::Int, Repr::F64);
                            self.indirect_call(
                                Callee::Closure(cb),
                                vec![arg, at],
                                Ty::Bool,
                                Repr::Int,
                            )
                        }
                    };
                    let keep = self.materialise(rv, Ty::Bool, Repr::Int);
                    let go = self.fresh();
                    self.terminate(Term::If { cond: keep, then: go, else_: step });
                    self.start(go);
                }
            }
        }

        match (&sink, sink_cb) {
            (Sink::Collect, _) => {
                let er = self.elem_r(&vty);
                let (conv, ct, cr) = self.convert(RValue::Use(val), vty.clone(), vr, &vty, er);
                let v = self.materialise(conv, ct, cr);
                let slot = self.slot_temp(vty.clone(), er, &Operand::Copy(Place::Local(out)));
                let call = self.rt_call(
                    "ts_array_push_slot",
                    vec![Operand::Copy(Place::Local(out))],
                    vty.clone(),
                    er,
                );
                self.emit(StmtKind::Assign(Place::Local(slot), call));
                self.emit(StmtKind::Assign(Place::Cell(slot), RValue::Use(v)));
            }
            (Sink::Reduce { cb, .. }, closure) => {
                let acc = (Operand::Copy(Place::Local(out)), ty.clone(), repr);
                let rv = match closure {
                    None => {
                        let feed = [acc, (val, vty.clone(), vr)];
                        self.inline_callback(cb, &feed, &ty, Some(repr))?
                            .expect("a callback with no closure is built in place")
                            .0
                    }
                    Some(f) => {
                        let arg = self.coerce(val, vty.clone(), vr, Repr::F64);
                        self.indirect_call(
                            Callee::Closure(f),
                            vec![acc.0, arg],
                            ty.clone(),
                            repr,
                        )
                    }
                };
                self.emit(StmtKind::Assign(Place::Local(out), rv));
            }
            (Sink::Search { cb, kind }, closure) => {
                let c = sink_counter.expect("a search counts");
                let at =
                    self.into_temp(RValue::Use(Operand::Copy(Place::Local(c))), Ty::Num, Repr::Int);
                self.emit(StmtKind::Assign(
                    Place::Local(c),
                    RValue::Binary(
                        BinOp::Add,
                        Operand::Copy(Place::Local(c)),
                        Operand::Const(Const::Int(1)),
                    ),
                ));
                let rv = match closure {
                    None => {
                        let feed = [(val.clone(), vty.clone(), vr), (at.clone(), Ty::Num, Repr::Int)];
                        self.inline_callback(cb, &feed, &Ty::Bool, Some(Repr::Int))?
                            .expect("a callback with no closure is built in place")
                            .0
                    }
                    Some(f) => {
                        let idx = self.coerce(at.clone(), Ty::Num, Repr::Int, Repr::F64);
                        let arg = self.coerce(val.clone(), vty.clone(), vr, Repr::F64);
                        self.indirect_call(
                            Callee::Closure(f),
                            vec![arg, idx],
                            Ty::Bool,
                            Repr::Int,
                        )
                    }
                };
                let answer = self.materialise(rv, Ty::Bool, Repr::Int);
                let hit = self.fresh();
                let miss = self.fresh();
                // `every` stops on the callback that says no, so its two arms
                // are the other way round.
                if kind.stops_on() {
                    self.terminate(Term::If { cond: answer, then: hit, else_: miss });
                } else {
                    self.terminate(Term::If { cond: answer, then: miss, else_: hit });
                }
                self.start(hit);
                let found = match kind {
                    Search::Some => (RValue::Use(Operand::Const(Const::Bool(true))), Ty::Bool, Repr::Int),
                    Search::Every => (RValue::Use(Operand::Const(Const::Bool(false))), Ty::Bool, Repr::Int),
                    Search::FindIndex => (RValue::Use(at), Ty::Num, Repr::Int),
                    Search::Find => (RValue::Use(val), vty.clone(), vr),
                };
                let (conv, _, _) = self.convert(found.0, found.1, found.2, &ty, repr);
                self.emit(StmtKind::Assign(Place::Local(out), conv));
                self.terminate(Term::Goto(exit));
                self.start(miss);
            }
            (Sink::ForEach { cb }, closure) => {
                let c = sink_counter.expect("forEach counts");
                let cur =
                    self.into_temp(RValue::Use(Operand::Copy(Place::Local(c))), Ty::Num, Repr::Int);
                self.emit(StmtKind::Assign(
                    Place::Local(c),
                    RValue::Binary(
                        BinOp::Add,
                        Operand::Copy(Place::Local(c)),
                        Operand::Const(Const::Int(1)),
                    ),
                ));
                let rv = match closure {
                    None => {
                        let feed = [(val, vty.clone(), vr), (cur, Ty::Num, Repr::Int)];
                        self.inline_callback(cb, &feed, &Ty::Void, Some(Repr::Int))?
                            .expect("a callback with no closure is built in place")
                            .0
                    }
                    Some(f) => {
                        let cur = self.coerce(cur, Ty::Num, Repr::Int, Repr::F64);
                        let arg = self.coerce(val, vty.clone(), vr, Repr::F64);
                        self.indirect_call(
                            Callee::Closure(f),
                            vec![arg, cur],
                            Ty::Void,
                            Repr::Int,
                        )
                    }
                };
                self.emit(StmtKind::Eval(rv));
            }
        }
        self.terminate(Term::Goto(step));

        self.start(step);
        self.emit(StmtKind::Assign(
            Place::Local(idx),
            RValue::Binary(
                BinOp::Add,
                Operand::Copy(Place::Local(idx)),
                Operand::Const(Const::Int(1)),
            ),
        ));
        self.terminate(Term::Goto(head));

        self.start(exit);
        if matches!(sink, Sink::ForEach { .. }) {
            return Ok((RValue::Use(Operand::Const(Const::Undef)), ty, repr));
        }
        Ok((RValue::Use(Operand::Copy(Place::Local(out))), ty, repr))
    }

    /// The closure a fused chain has to build for a callback, or `None` where
    /// the body is built in place instead and there is nothing to allocate.
    fn callback_value(&mut self, cb: &'a Expression<'a>) -> R<Option<Operand>> {
        if self.inlinable_callback(cb) {
            return Ok(None);
        }
        let (rv, t, r) = self.expr(cb)?;
        Ok(Some(self.materialise(rv, t, r)))
    }

    /// Build a fusable callback's body where the call would have gone.
    ///
    /// `pure_lambda` has already restricted these to an inline arrow or
    /// function whose body contains no call and no assignment, so the body is
    /// an expression over its parameters and whatever the enclosing frame
    /// already holds. Binding the parameters to the loop's own locals and
    /// building that expression removes the closure, the call, and the
    /// widening the closure ABI would otherwise impose on every element: a
    /// number crosses that boundary as a double, so an integer payload would
    /// pay a conversion each way per element per link.
    ///
    /// `None` means the callback is not one of the shapes this handles and the
    /// caller should fall back to calling it.
    fn inline_callback(
        &mut self,
        cb: &'a Expression<'a>,
        args: &[(Operand, Ty, Repr)],
        want: &Ty,
        wr: Option<Repr>,
    ) -> R<Option<(RValue, Ty, Repr)>> {
        let Some((params, body)) = self.inlinable_shape(cb) else { return Ok(None) };
        for (p, (val, ty, repr)) in params.items.iter().zip(args) {
            let BindingPattern::BindingIdentifier(id) = &p.pattern else { unreachable!() };
            let Some(sym) = self.sym_of(id) else { unreachable!() };
            let pty = self.var_ty(sym);
            let prepr = self.var_repr(sym);
            let l = self.body.new_local(pty.clone(), prepr, Some(id.name.to_string()));
            let (rv, _, _) =
                self.convert(RValue::Use(val.clone()), ty.clone(), *repr, &pty, prepr);
            self.emit(StmtKind::Assign(Place::Local(l), rv));
            self.vars.insert(sym, l);
        }
        let (rv, t, r) = self.expr(body)?;
        let wr = wr.unwrap_or(r);
        Ok(Some(self.convert(rv, t, r, want, wr)))
    }

    fn inlinable_callback(&self, cb: &'a Expression<'a>) -> bool {
        self.inlinable_shape(cb).is_some()
    }

    /// The parameters and single body expression of a callback that can be
    /// built in place, or `None` where one of the shapes rules it out.
    fn inlinable_shape(
        &self,
        cb: &'a Expression<'a>,
    ) -> Option<(&'a FormalParameters<'a>, &'a Expression<'a>)> {
        let (params, body) = match cb.without_parentheses() {
            Expression::ArrowFunctionExpression(f) if !f.r#async => {
                let body = match &f.body {
                    ArrowFunctionBody::FunctionBody(b) => single_return(&b.statements),
                    other => other.as_expression(),
                };
                (&f.params, body?)
            }
            Expression::FunctionExpression(f) if !f.r#async && !f.generator => {
                let body = f.body.as_ref().and_then(|b| single_return(&b.statements))?;
                (&f.params, body)
            }
            _ => return None,
        };
        // A parameter the callback shares with a closure of its own lives in a
        // cell, and there is no cell here to share.
        for p in params.items.iter() {
            let BindingPattern::BindingIdentifier(id) = &p.pattern else { return None };
            match self.sym_of(id) {
                Some(s) if !self.a.boxed.contains(&s) => {}
                _ => return None,
            }
        }
        Some((params, body))
    }

    /// Whether this call is the end of a chain of array adapters worth fusing,
    /// and if so what the chain is.
    ///
    /// `a.map(f).filter(g).reduce(h, 0)` is three loops and two arrays nobody
    /// ever sees. Fusing them is only sound if the callbacks cannot observe one
    /// another, because unfused runs every `f` before any `g` and fused
    /// interleaves them. `pure_lambda` is what decides that, conservatively.
    pub(in crate::build) fn fusable(
        &self,
        c: &'a CallExpression<'a>,
        m: &'a StaticMemberExpression<'a>,
    ) -> Option<Chain<'a>> {
        let sink = match m.property.name.as_str() {
            "map" | "filter" => Sink::Collect,
            "reduce" => Sink::Reduce {
                cb: c.arguments.first()?.as_expression()?,
                seed: c.arguments.get(1)?.as_expression()?,
            },
            "forEach" => Sink::ForEach { cb: c.arguments.first()?.as_expression()? },
            prop @ ("some" | "every" | "find" | "findIndex") => Sink::Search {
                cb: c.arguments.first()?.as_expression()?,
                kind: match prop {
                    "some" => Search::Some,
                    "every" => Search::Every,
                    "find" => Search::Find,
                    _ => Search::FindIndex,
                },
            },
            _ => return None,
        };
        // For `map` and `filter` the outermost call is itself an adapter.
        let mut adapters: Vec<Adapter<'a>> = Vec::new();
        let mut cur: &'a Expression<'a> = &m.object;
        if matches!(sink, Sink::Collect) {
            adapters.push(self.adapter_of(c, m)?);
        }
        while let Expression::CallExpression(inner) = cur.without_parentheses() {
            let Expression::StaticMemberExpression(im) = &inner.callee else { break };
            if !matches!(im.property.name.as_str(), "map" | "filter") {
                break;
            }
            let Some(a) = self.adapter_of(inner, im) else { break };
            adapters.push(a);
            cur = &im.object;
        }
        // One adapter and a collecting sink is already one loop.
        let loops = adapters.len() + usize::from(!matches!(sink, Sink::Collect));
        if loops < 2 {
            return None;
        }
        if !matches!(self.node_ty(cur.node_id()).inner(), Ty::Array(_)) {
            return None;
        }
        let ok = adapters.iter().all(|a| self.pure_lambda(a.cb()))
            && match &sink {
                Sink::Collect => true,
                Sink::Reduce { cb, .. } | Sink::ForEach { cb } | Sink::Search { cb, .. } => {
                    self.pure_lambda(cb)
                }
            };
        if !ok {
            return None;
        }
        adapters.reverse();
        Some(Chain { source: cur, adapters, sink })
    }

    fn adapter_of(
        &self,
        c: &'a CallExpression<'a>,
        m: &'a StaticMemberExpression<'a>,
    ) -> Option<Adapter<'a>> {
        let cb = c.arguments.first()?.as_expression()?;
        if !matches!(self.node_ty(m.object.node_id()).inner(), Ty::Array(_)) {
            return None;
        }
        match m.property.name.as_str() {
            "map" => {
                let out = self.node_ty(c.node_id()).inner().clone().into_elem()?;
                Some(Adapter::Map { cb, out })
            }
            "filter" => Some(Adapter::Filter { cb }),
            _ => None,
        }
    }

    /// A callback nothing else can notice running.
    ///
    /// Deliberately narrow: an inline arrow or function whose body only reads
    /// and computes. A call inside it could do anything, and an assignment
    /// could be seen by the next adapter, so both rule it out. That still
    /// covers what a chain is normally written with.
    fn pure_lambda(&self, e: &Expression<'a>) -> bool {
        let pure_expr = |e: &Expression<'a>| self.pure_expr(e);
        fn pure_stmt_of<'x>(
            pure_expr: &impl Fn(&Expression<'x>) -> bool,
            s: &Statement<'x>,
        ) -> bool {
            match s {
                Statement::ReturnStatement(r) => {
                    r.argument.as_ref().map(pure_expr).unwrap_or(true)
                }
                Statement::IfStatement(i) => {
                    pure_expr(&i.test)
                        && pure_stmt_of(pure_expr, &i.consequent)
                        && i.alternate.as_ref().map(|a| pure_stmt_of(pure_expr, a)).unwrap_or(true)
                }
                Statement::BlockStatement(b) => {
                    b.body.iter().all(|x| pure_stmt_of(pure_expr, x))
                }
                Statement::EmptyStatement(_) => true,
                _ => false,
            }
        }
        match e.without_parentheses() {
            Expression::ArrowFunctionExpression(f) => {
                if f.r#async {
                    return false;
                }
                match &f.body {
                    ArrowFunctionBody::FunctionBody(b) => {
                        b.statements.iter().all(|s| pure_stmt_of(&pure_expr, s))
                    }
                    other => other.as_expression().map(&pure_expr).unwrap_or(false),
                }
            }
            Expression::FunctionExpression(f) => match &f.body {
                Some(b) if !f.r#async && !f.generator => {
                    b.statements.iter().all(|s| pure_stmt_of(&pure_expr, s))
                }
                _ => false,
            },
            _ => false,
        }
    }

    /// An expression a fused callback may contain: one that computes a value
    /// and leaves nothing behind for another callback to notice.
    ///
    /// Allocating is not an effect here, because no callback can observe
    /// another's allocation. Reading the clock or the random source is, since
    /// interleaving changes which value each callback is handed.
    pub(in crate::build) fn pure_expr(&self, e: &Expression<'a>) -> bool {
        self.pure_expr_inner(e)
    }

    fn pure_expr_inner(&self, e: &Expression<'a>) -> bool {
        {
            let pure_expr = |x: &Expression<'a>| self.pure_expr_inner(x);
            match e.without_parentheses() {
                Expression::NumericLiteral(_)
                | Expression::StringLiteral(_)
                | Expression::BooleanLiteral(_)
                | Expression::NullLiteral(_)
                | Expression::Identifier(_)
                | Expression::ThisExpression(_) => true,
                Expression::TemplateLiteral(t) => t.expressions.iter().all(pure_expr),
                Expression::BinaryExpression(b) => pure_expr(&b.left) && pure_expr(&b.right),
                Expression::LogicalExpression(l) => pure_expr(&l.left) && pure_expr(&l.right),
                Expression::UnaryExpression(u) => {
                    u.operator != UnaryOperator::Delete && pure_expr(&u.argument)
                }
                Expression::ConditionalExpression(c) => {
                    pure_expr(&c.test) && pure_expr(&c.consequent) && pure_expr(&c.alternate)
                }
                Expression::StaticMemberExpression(m) => pure_expr(&m.object),
                Expression::ComputedMemberExpression(m) => {
                    pure_expr(&m.object) && pure_expr(&m.expression)
                }
                Expression::TSAsExpression(a) => pure_expr(&a.expression),
                Expression::TSSatisfiesExpression(a) => pure_expr(&a.expression),
                Expression::TSNonNullExpression(a) => pure_expr(&a.expression),
                Expression::CallExpression(c) => {
                    self.pure_call(c) && c.arguments.iter().all(|a| {
                        a.as_expression().map(&pure_expr).unwrap_or(false)
                    })
                }
                _ => false,
            }
        }
    }

    /// A call that computes its answer from its arguments and does nothing
    /// else. The receiver's type is what decides it, because the name alone
    /// says nothing: `push` on an array mutates and `padStart` on a string
    /// does not.
    fn pure_call(&self, c: &CallExpression<'a>) -> bool {
        let Expression::StaticMemberExpression(m) = &c.callee else { return false };
        let prop = m.property.name.as_str();
        // `Math` and `Number` are names nothing in the program bound.
        if let Expression::Identifier(obj) = &m.object {
            if self.sym_of_ref(obj).is_none() {
                return match obj.name.as_str() {
                    // Every other `Math` entry is a function of its arguments.
                    // `random` is the one that is not, and interleaving would
                    // change which value each callback is handed.
                    "Math" => prop != "random",
                    "Number" => true,
                    _ => false,
                };
            }
        }
        if !self.pure_expr_inner(&m.object) {
            return false;
        }
        match self.node_ty(m.object.node_id()).inner() {
            // Every entry in these two tables answers from its arguments and
            // leaves the receiver alone.
            Ty::Str => crate::api::find("String.prototype", prop).is_some(),
            Ty::Num | Ty::NumSet(_) => {
                crate::api::find("Number.prototype", prop).is_some()
            }
            _ => false,
        }
    }
}
