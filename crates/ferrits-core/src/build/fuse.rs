//! Chain fusion: `a.map(f).filter(g).reduce(h)` as one loop rather than three
//! arrays. What decides whether a chain can fuse, and what a fused step becomes.

use std::sync::Arc;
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
        let Chain { source, adapters, sink, over_iter } = chain;
        let (srv, sty, sr) = self.expr(source)?;
        let mut recv = self.materialise(srv, sty.clone(), sr);
        // An iterator is walked through the dense snapshot it hands back, and
        // that is the whole of what it costs: the elements are already an
        // array the runtime built, and taking the rest of them leaves the
        // iterator exhausted, which is what consuming one does.
        // No `runtime_array` here, and that is not an omission: whoever built
        // the iterator answered that question already. A snapshot the runtime
        // filled came through `ts_map_keys` and its like, each of which asks
        // first; everything else wraps a payload this compiler wrote. What
        // `ts_iter_rest` does is copy those bytes, so the representation on
        // the way out is the one on the way in either way.
        // The iterator itself, kept where there is one: the chain walks the
        // copy `ts_iter_rest` hands over, and where it stops is where the
        // iterator's own cursor belongs. Without this a `take` drained its
        // source, so `it.take(2)` on four elements left none where node leaves
        // two, which `tests/conformance/iterators.ts` now pins.
        let mut walked = None;
        let sty = if over_iter {
            let elem = crate::api::elem_of(&sty);
            let arr = Ty::Array(Arc::new(elem));
            let it = recv.clone();
            let rv = self.rt_call("ts_iter_rest", vec![recv], arr.clone(), Repr::F64);
            recv = self.materialise(rv, arr.clone(), Repr::F64);
            walked = Some((it, recv.clone()));
            arr
        } else {
            sty
        };
        let Some(base) = recv.local() else {
            return err(self.file, span, "fusing over this expression is not supported yet");
        };
        let recv_prim = match sty.inner() {
            Ty::TypedArray(p) => Some(*p),
            _ => None,
        };
        let (src_elem, src_repr) = match recv_prim {
            Some(p) => (p.elem_ty(), p.repr()),
            None => {
                let Some(elem) = sty.inner().clone().into_elem() else {
                    return err(self.file, span, "fusing needs an array");
                };
                let r = self.elem_r(&elem);
                (elem, r)
            }
        };

        // Callbacks are evaluated once, before the loop, in source order. One
        // that is built in place has no closure to evaluate, and an arrow
        // expression has nothing observable about evaluating it anyway.
        let mut cbs: Vec<Option<Operand>> = Vec::new();
        for a in &adapters {
            cbs.push(match a.cb() {
                Some(cb) => self.callback_value(cb)?,
                None => None,
            });
        }
        // `take` and `drop` take their count once, before the loop, which is
        // where node evaluates it too.
        let mut counts: Vec<Option<Operand>> = Vec::new();
        for a in &adapters {
            counts.push(match a {
                Adapter::Take { n } | Adapter::Drop { n } => {
                    let (rv, t, r) = self.expr_as(n, &Ty::Num, Repr::F64)?;
                    let v = self.materialise(rv, t, r);
                    // A NaN or a negative is a `RangeError` before the walk
                    // starts, and a fraction truncates. Both are the
                    // specification's, and neither is something a comparison
                    // against a counter would answer the same way.
                    let rv = self.rt_call("ts_iter_limit", vec![v], Ty::Num, Repr::Int);
                    Some(self.materialise(rv, Ty::Num, Repr::Int))
                }
                _ => None,
            });
        }
        let sink_cb = match &sink {
            Sink::Reduce { cb, .. } | Sink::Search { cb, .. } => self.callback_value(cb)?,
            Sink::ForEach { cb } => {
                if let Some(prim) = recv_prim
                    && adapters.is_empty()
                    && self.inlinable_foreach_callback(cb, prim)
                {
                    None
                } else {
                    self.callback_value(cb)?
                }
            }
            Sink::Collect => None,
        };

        // The state the sink accumulates into. A collecting chain accumulates
        // into an array whatever it answers with: an iterator chain answers
        // another iterator, and that is the same array with a cursor in front
        // of it, wrapped once at the end rather than per element.
        let collect_ty = match &sink {
            Sink::Collect => Ty::Array(Arc::new(crate::api::elem_of(&ty))),
            _ => ty.clone(),
        };
        let out = self.temp(collect_ty.clone(), repr);
        match &sink {
            Sink::Collect => {
                let out_elem = crate::api::elem_of(&ty);
                let (size, _) = out_elem.layout(self.elem_r(&out_elem), self.a.target);
                let rv = self.rt_call(
                    "ts_array_new",
                    vec![
                        Operand::Const(Const::Int(size as i64)),
                        Operand::Const(Const::Int(0)),
                        elem_ops_operand(&out_elem),
                    ],
                    collect_ty,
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
        // How many each `take` has passed on and each `drop` has swallowed.
        let mut seen: Vec<Option<LocalId>> = Vec::new();
        for a in &adapters {
            seen.push(match a {
                Adapter::Take { .. } | Adapter::Drop { .. } => {
                    let c = self.body.new_temp(Ty::Num, Repr::Int);
                    self.emit(StmtKind::Assign(
                        Place::Local(c),
                        RValue::Use(Operand::Const(Const::Int(0))),
                    ));
                    Some(c)
                }
                _ => None,
            });
        }
        let sink_counter = match &sink {
            Sink::ForEach { .. } if adapters.is_empty() => None,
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
        // A typed array's length is fixed across iteration, matching Node's
        // `TypedArray.prototype.forEach` snapshot of `[[ArrayLength]]`.
        let fixed_len = recv_prim
            .map(|_| self.into_temp(RValue::Len(recv.clone()), Ty::Num, Repr::Int));

        let head = self.fresh();
        let body_b = self.fresh();
        let step = self.fresh();
        let exit = self.fresh();
        self.terminate(Term::Goto(head));

        self.start(head);
        let len = match &fixed_len {
            Some(l) => l.clone(),
            None => self.into_temp(RValue::Len(recv.clone()), Ty::Num, Repr::Int),
        };
        let more = self.into_temp(
            RValue::Binary(BinOp::Lt, Operand::Copy(Place::Local(idx)), len),
            Ty::Bool,
            Repr::Int,
        );
        self.terminate(Term::If { cond: more, then: body_b, else_: exit });

        self.start(body_b);
        // Every `take` asks whether it is finished before anything upstream
        // runs, because that is what pulling means: a `take` that has had its
        // count never asks its source again, so the `map` in front of it never
        // sees the element after the last one. Checking at the stage's own
        // position instead ran that callback one time too many.
        for (k, a) in adapters.iter().enumerate() {
            let Adapter::Take { .. } = a else { continue };
            let (Some(n), Some(c)) = (counts[k].clone(), seen[k]) else {
                return err(self.file, span, "`take` needs a count");
            };
            let more = self.into_temp(
                RValue::Binary(BinOp::Lt, Operand::Copy(Place::Local(c)), n),
                Ty::Bool,
                Repr::Int,
            );
            let go = self.fresh();
            self.terminate(Term::If { cond: more, then: go, else_: exit });
            self.start(go);
        }
        let load = RValue::Load(Place::Index {
            base,
            index: Box::new(Operand::Copy(Place::Local(idx))),
        });
        let (load, item_ty, item_repr) = match recv_prim {
            Some(p) => self.elem_after_load(p, load),
            None => (load, src_elem, src_repr),
        };
        let mut val = self.into_temp(load, item_ty.clone(), item_repr);
        let mut vty = if item_ty.is_num() { Ty::Num } else { item_ty };
        let mut vr = item_repr;

        for (k, a) in adapters.iter().enumerate() {
            // `take` and `drop` hand nothing to a callback, so neither reads
            // an index and neither burns one: the link after them counts the
            // elements that got through, which is what its own counter is.
            let at = match (a.cb().is_some(), k) {
                (false, _) => Operand::Const(Const::Int(0)),
                (true, 0) => Operand::Copy(Place::Local(idx)),
                (true, _) => {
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
            let bump = |b: &mut Self, c: LocalId| {
                b.emit(StmtKind::Assign(
                    Place::Local(c),
                    RValue::Binary(
                        BinOp::Add,
                        Operand::Copy(Place::Local(c)),
                        Operand::Const(Const::Int(1)),
                    ),
                ));
            };
            match a {
                // The test is at the top of the body; what is left here is
                // the count of what got through, which is what the next
                // element's test reads.
                Adapter::Take { .. } => {
                    let Some(c) = seen[k] else {
                        return err(self.file, span, "`take` needs a count");
                    };
                    bump(self, c);
                }
                Adapter::Drop { .. } => {
                    let (Some(n), Some(c)) = (counts[k].clone(), seen[k]) else {
                        return err(self.file, span, "`drop` needs a count");
                    };
                    let early = self.into_temp(
                        RValue::Binary(BinOp::Lt, Operand::Copy(Place::Local(c)), n),
                        Ty::Bool,
                        Repr::Int,
                    );
                    let skip = self.fresh();
                    let go = self.fresh();
                    self.terminate(Term::If { cond: early, then: skip, else_: go });
                    self.start(skip);
                    bump(self, c);
                    self.terminate(Term::Goto(step));
                    self.start(go);
                }
                Adapter::Map { out: o, cb } => {
                    let (rv, rt, rr) = match cbs[k].clone() {
                        None => self
                            .inline_callback(cb, &feed, o, None)?
                            .expect("a callback with no closure is built in place"),
                        Some(cb) => {
                            let arg = self.coerce(val.clone(), vty.clone(), vr, Repr::F64);
                            let at = self.coerce(at, Ty::Num, Repr::Int, Repr::F64);
                            let mut args = vec![arg, at];
                            self.pad_to_lambda(&cb, &mut args);
                            let rv = self.closure_call(Callee::Closure(cb), args, 2, o.clone(), Repr::F64);
                            (rv, o.clone(), Repr::F64)
                        }
                    };
                    val = self.materialise(rv, rt, rr);
                    vty = o.clone();
                    vr = rr;
                }
                Adapter::Filter { cb } => {
                    let rv = match cbs[k].clone() {
                        None => {
                            self.inline_callback(cb, &feed, &Ty::Bool, Some(Repr::Int))?
                                .expect("a callback with no closure is built in place")
                                .0
                        }
                        Some(cb) => {
                            let arg = self.coerce(val.clone(), vty.clone(), vr, Repr::F64);
                            let at = self.coerce(at, Ty::Num, Repr::Int, Repr::F64);
                            let mut args = vec![arg, at];
                            self.pad_to_lambda(&cb, &mut args);
                            self.closure_call(Callee::Closure(cb), args, 2, Ty::Bool, Repr::Int)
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
                        let mut args = vec![acc.0, arg];
                        self.pad_to_lambda(&f, &mut args);
                        self.closure_call(Callee::Closure(f), args, 2, ty.clone(), repr)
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
                        let mut args = vec![arg, idx];
                        self.pad_to_lambda(&f, &mut args);
                        self.closure_call(Callee::Closure(f), args, 2, Ty::Bool, Repr::Int)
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
                let cur = match sink_counter {
                    Some(c) => {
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
                    None => Operand::Copy(Place::Local(idx)),
                };
                match closure {
                    None => {
                        let feed = if adapters.is_empty() {
                            vec![
                                (val, vty.clone(), vr),
                                (cur, Ty::Num, Repr::Int),
                                (recv, sty, sr),
                            ]
                        } else {
                            vec![
                                (val, vty.clone(), vr),
                                (cur, Ty::Num, Repr::Int),
                            ]
                        };
                        if let Some((rv, rt, rr)) = self.inline_callback(cb, &feed, &Ty::Void, Some(Repr::Int))? {
                            if crate::mir::rc_managed(&rt) {
                                self.into_temp(rv, rt, rr);
                            } else {
                                self.emit(StmtKind::Eval(rv));
                            }
                        } else {
                            self.inline_foreach_body(cb, &feed, None)?;
                        }
                    }
                    Some(f) => {
                        let cur = self.coerce(cur, Ty::Num, Repr::Int, Repr::F64);
                        let arg = self.coerce(val, vty.clone(), vr, Repr::F64);
                        // A reference the body answers is the loop's to let go.
                        let answers = match self.node_ty(cb.node_id()).inner() {
                            Ty::Fn(sig) if crate::mir::rc_managed(&sig.ret) => sig.ret.clone(),
                            _ => Ty::Void,
                        };
                        let mut args = vec![arg, cur];
                        self.pad_to_lambda(&f, &mut args);
                        let rv = self.closure_call(Callee::Closure(f), args, 2, answers.clone(), Repr::F64);
                        if answers != Ty::Void {
                            self.into_temp(rv, answers, Repr::F64);
                        } else {
                            self.emit(StmtKind::Eval(rv));
                        }
                    }
                }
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
        // How far the chain read, put back on the iterator it read from. `idx`
        // is the source index and is live here, so what is left unread is the
        // copy's length less that.
        if let Some((it, rest)) = walked {
            let taken = self.into_temp(RValue::Len(rest), Ty::Num, Repr::Int);
            let left = self.into_temp(
                RValue::Binary(BinOp::Sub, taken, Operand::Copy(Place::Local(idx))),
                Ty::Num,
                Repr::Int,
            );
            let rv = self.rt_call("ts_iter_seek_back", vec![it, left], Ty::Void, Repr::Int);
            self.emit(StmtKind::Eval(rv));
        }
        if matches!(sink, Sink::ForEach { .. }) {
            return Ok((RValue::Use(Operand::Const(Const::Undef)), ty, repr));
        }
        // A chain over an iterator that produced one hands the array it filled
        // to a cursor. The array has no other owner, so this is the wrapping
        // `values()` does and not a copy.
        if matches!(ty.inner(), Ty::Iter(_)) {
            let arr = Operand::Copy(Place::Local(out));
            let rv = self.rt_call("ts_iter_new", vec![arr], ty.clone(), repr);
            return Ok((rv, ty, repr));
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

    /// Build a `forEach` arrow callback directly inside the fused loop so no
    /// closure or environment is allocated per call. When `recv_narrow` is
    /// provided (`(sym, local)`), temporarily narrows that receiver variable to
    /// the concrete array/typed-array local inside the callback body.
    pub(in crate::build) fn inline_foreach_body(
        &mut self,
        cb: &'a Expression<'a>,
        args: &[(Operand, Ty, Repr)],
        recv_narrow: Option<(SymbolId, LocalId)>,
    ) -> R<()> {
        let Expression::ArrowFunctionExpression(f) = cb.without_parentheses() else {
            unreachable!("inlinable_foreach_callback requires an arrow function");
        };
        let mut bound = Vec::with_capacity(f.params.items.len());
        let mut prev_vars = Vec::with_capacity(f.params.items.len() + 1);
        if let Some((rsym, rlocal)) = recv_narrow
            && let Some(&orig) = self.vars.get(&rsym)
            && !self.a.boxed.contains(&rsym)
            && !self.body.locals[orig as usize].boxed
            && matches!(self.body.locals[orig as usize].ty.inner(), Ty::Unknown | Ty::Any)
            && !f.params.items.iter().any(|p| {
                matches!(&p.pattern, BindingPattern::BindingIdentifier(id) if self.sym_of(id) == Some(rsym))
            })
            && !self.foreach_body_assigns_sym(f, rsym)
        {
            prev_vars.push((rsym, self.vars.insert(rsym, rlocal)));
        }
        for (idx, (p, (val, ty, repr))) in f.params.items.iter().zip(args).enumerate() {
            let BindingPattern::BindingIdentifier(id) = &p.pattern else { unreachable!() };
            let Some(sym) = self.sym_of(id) else { unreachable!() };
            let mut pty = self.var_ty(sym);
            let mut prepr = self.var_repr(sym);
            // Narrow unannotated `unknown`/`any` callback parameters `(v, i)` to
            // the known loop element / integer index types when never reassigned,
            // avoiding per-iteration heap boxing/unboxing of numbers.
            if matches!(pty.inner(), Ty::Unknown | Ty::Any)
                && idx <= 1
                && ty.is_num()
                && !self.foreach_body_assigns_sym(f, sym)
            {
                pty = Ty::Num;
                prepr = *repr;
            }
            let l = self.body.new_local(pty.clone(), prepr, Some(id.name.to_string()));
            self.emit(StmtKind::StorageLive(l));
            let (rv, _, _) =
                self.convert(RValue::Use(val.clone()), ty.clone(), *repr, &pty, prepr);
            self.emit(StmtKind::Assign(Place::Local(l), rv));
            prev_vars.push((sym, self.vars.insert(sym, l)));
            bound.push(l);
        }
        let eval_discard = |this: &mut Self, expr: &'a Expression<'a>| -> R<()> {
            this.discard = matches!(
                expr,
                Expression::AssignmentExpression(_) | Expression::YieldExpression(_)
            );
            if let Expression::CallExpression(c) = expr.without_parentheses() {
                this.discarded_calls.insert(c.node_id());
            }
            let (rv, ty, repr) = this.expr(expr)?;
            this.discard = false;
            if ty == Ty::Void && matches!(rv, RValue::Use(Operand::Const(Const::Undef))) {
                return Ok(());
            }
            if crate::mir::rc_managed(&ty) {
                let o = this.into_temp(rv, ty, repr);
                this.emit(StmtKind::Eval(RValue::Use(o)));
            } else {
                this.emit(StmtKind::Eval(rv));
            }
            Ok(())
        };
        let body_res = match &f.body {
            ArrowFunctionBody::FunctionBody(fb) => {
                if let [Statement::ReturnStatement(r)] = fb.statements.as_slice() {
                    if let Some(arg) = &r.argument {
                        eval_discard(self, arg)
                    } else {
                        Ok(())
                    }
                } else {
                    self.scoped(&fb.statements)
                }
            }
            other => {
                if let Some(expr) = other.as_expression() {
                    eval_discard(self, expr)
                } else {
                    Ok(())
                }
            }
        };
        for (sym, prev) in prev_vars.into_iter().rev() {
            if let Some(old) = prev {
                self.vars.insert(sym, old);
            } else {
                self.vars.remove(&sym);
            }
        }
        body_res?;
        for l in bound {
            self.emit(StmtKind::StorageDead(l));
        }
        Ok(())
    }

    /// Whether `cb` is a `TypedArray.prototype.forEach` arrow callback that can
    /// be inlined directly into a zero-allocation indexed loop.
    pub(in crate::build) fn inlinable_foreach_callback(&self, cb: &'a Expression<'a>, prim: crate::ty::Prim) -> bool {
        let et = prim.elem_ty();
        let recv_ty = Ty::TypedArray(prim);
        self.inlinable_foreach_callback_for(cb, &et, &recv_ty)
    }

    /// Whether `cb` is an `Array.prototype.forEach` / `TypedArray.prototype.forEach`
    /// arrow callback that can be inlined directly into a zero-allocation loop.
    pub(in crate::build) fn inlinable_foreach_callback_for(
        &self,
        cb: &'a Expression<'a>,
        elem_ty: &Ty,
        recv_ty: &Ty,
    ) -> bool {
        let Expression::ArrowFunctionExpression(f) = cb.without_parentheses() else {
            return false;
        };
        if f.r#async || f.params.rest.is_some() || f.params.items.len() > 3 {
            return false;
        }
        if let ArrowFunctionBody::FunctionBody(fb) = &f.body
            && fb.statements.len() > 6
        {
            return false;
        }
        for (idx, p) in f.params.items.iter().enumerate() {
            if p.initializer.is_some() {
                return false;
            }
            let BindingPattern::BindingIdentifier(id) = &p.pattern else {
                return false;
            };
            let Some(sym) = self.sym_of(id) else {
                return false;
            };
            if self.a.boxed.contains(&sym) {
                return false;
            }
            let pty = self.var_ty(sym);
            let ok_ty = match idx {
                0 => {
                    pty == *elem_ty
                        || (elem_ty.is_num() && pty.is_num())
                        || matches!(pty.inner(), Ty::Unknown | Ty::Any)
                }
                1 => pty.is_num() || matches!(pty.inner(), Ty::Unknown | Ty::Any),
                2 => {
                    pty == *recv_ty
                        || matches!(pty.inner(), Ty::Unknown | Ty::Any)
                }
                _ => false,
            };
            if !ok_ty {
                return false;
            }
        }
        self.foreach_body_inlinable(f)
    }

    fn foreach_body_inlinable(&self, f: &'a ArrowFunctionExpression<'a>) -> bool {
        use oxc_ast_visit::Visit;
        struct Checker<'b, 'a> {
            b: &'b Builder<'a>,
            bad: bool,
            loop_depth: u32,
        }
        impl<'a> Visit<'a> for Checker<'_, 'a> {
            fn visit_return_statement(&mut self, _: &ReturnStatement<'a>) {
                self.bad = true;
            }
            fn visit_throw_statement(&mut self, _: &ThrowStatement<'a>) {
                self.bad = true;
            }
            fn visit_try_statement(&mut self, _: &TryStatement<'a>) {
                self.bad = true;
            }
            fn visit_break_statement(&mut self, it: &BreakStatement<'a>) {
                if self.loop_depth == 0 || it.label.is_some() {
                    self.bad = true;
                }
            }
            fn visit_continue_statement(&mut self, it: &ContinueStatement<'a>) {
                if self.loop_depth == 0 || it.label.is_some() {
                    self.bad = true;
                }
            }
            fn visit_labeled_statement(&mut self, _: &LabeledStatement<'a>) {
                self.bad = true;
            }
            fn visit_switch_statement(&mut self, _: &SwitchStatement<'a>) {
                self.bad = true;
            }
            fn visit_for_statement(&mut self, it: &ForStatement<'a>) {
                self.loop_depth += 1;
                oxc_ast_visit::walk::walk_for_statement(self, it);
                self.loop_depth -= 1;
            }
            fn visit_while_statement(&mut self, it: &WhileStatement<'a>) {
                self.loop_depth += 1;
                oxc_ast_visit::walk::walk_while_statement(self, it);
                self.loop_depth -= 1;
            }
            fn visit_do_while_statement(&mut self, it: &DoWhileStatement<'a>) {
                self.loop_depth += 1;
                oxc_ast_visit::walk::walk_do_while_statement(self, it);
                self.loop_depth -= 1;
            }
            fn visit_for_in_statement(&mut self, _: &ForInStatement<'a>) {
                self.bad = true;
            }
            fn visit_for_of_statement(&mut self, _: &ForOfStatement<'a>) {
                self.bad = true;
            }
            fn visit_function(&mut self, _: &Function<'a>, _: oxc_syntax::scope::ScopeFlags) {
                self.bad = true;
            }
            fn visit_arrow_function_expression(&mut self, _: &ArrowFunctionExpression<'a>) {
                self.bad = true;
            }
            fn visit_class(&mut self, _: &Class<'a>) {
                self.bad = true;
            }
            fn visit_await_expression(&mut self, _: &AwaitExpression<'a>) {
                self.bad = true;
            }
            fn visit_yield_expression(&mut self, _: &YieldExpression<'a>) {
                self.bad = true;
            }
            fn visit_super(&mut self, _: &Super) {
                self.bad = true;
            }
            fn visit_import_expression(&mut self, _: &ImportExpression<'a>) {
                self.bad = true;
            }
            fn visit_identifier_reference(&mut self, it: &IdentifierReference<'a>) {
                if it.name == "arguments" {
                    self.bad = true;
                }
            }
            fn visit_expression(&mut self, expr: &Expression<'a>) {
                if matches!(expr, Expression::ImportMeta(_) | Expression::NewTarget(_)) {
                    self.bad = true;
                    return;
                }
                oxc_ast_visit::walk::walk_expression(self, expr);
            }
            fn visit_variable_declaration(&mut self, it: &VariableDeclaration<'a>) {
                if !matches!(it.kind, VariableDeclarationKind::Const | VariableDeclarationKind::Let) {
                    self.bad = true;
                    return;
                }
                for decl in &it.declarations {
                    if let BindingPattern::BindingIdentifier(id) = &decl.id {
                        if !self.b.sym_of(id).is_some_and(|s| !self.b.a.boxed.contains(&s)) {
                            self.bad = true;
                            return;
                        }
                    } else {
                        self.bad = true;
                        return;
                    }
                }
                oxc_ast_visit::walk::walk_variable_declaration(self, it);
            }
        }
        let mut checker = Checker { b: self, bad: false, loop_depth: 0 };
        match &f.body {
            ArrowFunctionBody::FunctionBody(fb) => {
                if let [Statement::ReturnStatement(r)] = fb.statements.as_slice() {
                    if let Some(arg) = &r.argument {
                        checker.visit_expression(arg);
                    }
                } else {
                    checker.visit_function_body(fb);
                }
            }
            other => {
                if let Some(expr) = other.as_expression() {
                    checker.visit_expression(expr);
                } else {
                    return false;
                }
            }
        }
        !checker.bad
    }

    fn foreach_body_assigns_sym(&self, f: &'a ArrowFunctionExpression<'a>, target: SymbolId) -> bool {
        use oxc_ast_visit::Visit;
        struct AssignCheck<'b, 'a> {
            b: &'b Builder<'a>,
            target: SymbolId,
            assigned: bool,
        }
        impl<'a> Visit<'a> for AssignCheck<'_, 'a> {
            fn visit_simple_assignment_target(&mut self, it: &SimpleAssignmentTarget<'a>) {
                if let SimpleAssignmentTarget::AssignmentTargetIdentifier(id) = it
                    && self.b.sym_of_ref(id) == Some(self.target)
                {
                    self.assigned = true;
                }
                oxc_ast_visit::walk::walk_simple_assignment_target(self, it);
            }
            fn visit_assignment_target_pattern(&mut self, it: &AssignmentTargetPattern<'a>) {
                self.assigned = true;
                oxc_ast_visit::walk::walk_assignment_target_pattern(self, it);
            }
        }
        let mut c = AssignCheck { b: self, target, assigned: false };
        match &f.body {
            ArrowFunctionBody::FunctionBody(fb) => c.visit_function_body(fb),
            other => {
                if let Some(expr) = other.as_expression() {
                    c.visit_expression(expr);
                }
            }
        }
        c.assigned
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
        let name = m.property.name.as_str();
        // Standalone `TypedArray.prototype.forEach(cb)` with an inline arrow
        // callback fuses directly into an indexed loop with zero closure or
        // environment allocation. Typed arrays have fixed length and no holes.
        if name == "forEach"
            && !c.optional
            && !m.optional
            && !self.a.asserted_receivers.contains(&c.node_id())
            && c.arguments.len() == 1
            && let Ty::TypedArray(prim) = self.node_ty(m.object.node_id())
            && let Some(cb) = c.arguments[0].as_expression()
            && self.inlinable_foreach_callback(cb, prim)
        {
            return Some(Chain {
                source: &m.object,
                adapters: Vec::new(),
                sink: Sink::ForEach { cb },
                over_iter: false,
            });
        }
        // Which of the two chains this is, and so which links may be in it.
        // An iterator has `take` and `drop`; an array has neither, `slice`
        // being a copy rather than a stage.
        let over_iter = matches!(self.node_ty(m.object.node_id()).inner(), Ty::Iter(_));
        let stages: &[&str] =
            if over_iter { &["map", "filter", "take", "drop"] } else { &["map", "filter"] };
        let sink = match name {
            n if stages.contains(&n) => Sink::Collect,
            // An iterator's `toArray` is the collecting sink written out. An
            // array has no such member, its elements already being one.
            "toArray" if over_iter => Sink::Collect,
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
                    // An iterator has no `findIndex`, so this stays an array's.
                    _ if over_iter => return None,
                    _ => Search::FindIndex,
                },
            },
            _ => return None,
        };
        // For a stage the outermost call is itself an adapter.
        let mut adapters: Vec<Adapter<'a>> = Vec::new();
        let mut cur: &'a Expression<'a> = &m.object;
        if stages.contains(&name) {
            adapters.push(self.adapter_of(c, m, over_iter)?);
        }
        while let Expression::CallExpression(inner) = cur.without_parentheses() {
            let Expression::StaticMemberExpression(im) = &inner.callee else { break };
            if !stages.contains(&im.property.name.as_str()) {
                break;
            }
            let Some(a) = self.adapter_of(inner, im, over_iter) else { break };
            adapters.push(a);
            cur = &im.object;
        }
        if over_iter {
            // No two-loop minimum and no purity test, both of which are about
            // an optimisation this is not: one link over an iterator is still
            // the only loop there is, and fusing is what makes `take` stop the
            // callbacks in front of it rather than a rearrangement a callback
            // could notice.
            if !matches!(self.node_ty(cur.node_id()).inner(), Ty::Iter(_)) {
                return None;
            }
            adapters.reverse();
            return Some(Chain { source: cur, adapters, sink, over_iter });
        }
        // One adapter and a collecting sink is already one loop.
        let loops = adapters.len() + usize::from(!matches!(sink, Sink::Collect));
        if loops < 2 {
            return None;
        }
        if !matches!(self.node_ty(cur.node_id()).inner(), Ty::Array(_)) {
            return None;
        }
        let ok = adapters.iter().all(|a| a.cb().is_some_and(|cb| self.pure_lambda(cb)))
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
        Some(Chain { source: cur, adapters, sink, over_iter })
    }

    fn adapter_of(
        &self,
        c: &'a CallExpression<'a>,
        m: &'a StaticMemberExpression<'a>,
        over_iter: bool,
    ) -> Option<Adapter<'a>> {
        let recv = self.node_ty(m.object.node_id());
        let right = if over_iter {
            matches!(recv.inner(), Ty::Iter(_))
        } else {
            matches!(recv.inner(), Ty::Array(_))
        };
        if !right {
            return None;
        }
        match m.property.name.as_str() {
            "map" => {
                let out = crate::api::elem_of(&self.node_ty(c.node_id()));
                Some(Adapter::Map { cb: c.arguments.first()?.as_expression()?, out })
            }
            "filter" => Some(Adapter::Filter { cb: c.arguments.first()?.as_expression()? }),
            "take" => Some(Adapter::Take { n: c.arguments.first()?.as_expression()? }),
            "drop" => Some(Adapter::Drop { n: c.arguments.first()?.as_expression()? }),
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
                    other => other.as_expression().map(pure_expr).unwrap_or(false),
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
                        a.as_expression().map(pure_expr).unwrap_or(false)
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
        if let Expression::Identifier(obj) = &m.object
            && self.sym_of_ref(obj).is_none()
        {
            return match obj.name.as_str() {
                // Every other `Math` entry is a function of its arguments.
                // `random` is the one that is not, and interleaving would
                // change which value each callback is handed.
                "Math" => prop != "random",
                "Number" => true,
                _ => false,
            };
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
