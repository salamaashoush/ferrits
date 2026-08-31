//! `Array.prototype`, and the iteration its methods share.

use super::super::*;
use super::Cx;

impl<'a> Builder<'a> {
    pub(in crate::build) fn array_method(
        &mut self,
        prop: &str,
        recv: Operand,
        elem: &Ty,
        c: &'a CallExpression<'a>,
        ty: Ty,
        repr: Repr,
        span: Span,
    ) -> R<(RValue, Ty, Repr)> {
        let elem_repr = self.elem_r(elem);
        if matches!(
            prop,
            "map"
                | "filter"
                | "reduce"
                | "reduceRight"
                | "forEach"
                | "some"
                | "every"
                | "findIndex"
                | "find"
                | "findLast"
                | "findLastIndex"
        ) {
            return self.array_iter(prop, recv, elem, c, ty, repr, span);
        }
        match prop {
            "push" => {
                // The runtime grows the array and returns the slot to fill, so
                // the value is written through that pointer.
                let mut last = None;
                for arg in &c.arguments {
                    // `out.push(...xs)` is the loop it means. The length is
                    // not known when the call is compiled, which is why a
                    // spread into an arbitrary call is still refused; `push`
                    // is the one that has somewhere to put them one at a time.
                    if let Argument::SpreadElement(sp) = arg {
                        self.append_spread(&sp.argument, &recv, elem, elem_repr, span)?;
                        last = Some(());
                        continue;
                    }
                    let Some(e) = arg.as_expression() else {
                        return err(self.file, span, "spread arguments are not supported yet in the MIR builder");
                    };
                    let (rv, t, r) = self.elem_as(e, elem, elem_repr)?;
                    let v = self.materialise(rv, t, r);
                    let slot = self.slot_temp(elem.clone(), elem_repr, &recv);
                    let call =
                        self.rt_call("ts_array_push_slot", vec![recv.clone()], elem.clone(), elem_repr);
                    self.emit(StmtKind::Assign(Place::Local(slot), call));
                    self.emit(StmtKind::Assign(Place::Cell(slot), RValue::Use(v)));
                    last = Some(());
                }
                let _ = last;
                Ok((RValue::Len(recv), Ty::Num, Repr::Int))
            }
            // The same shape as `push`, at the other end. The runtime moves
            // the payload up and hands back the slot that opened at the front.
            "unshift" => {
                let mut n = 0;
                for arg in c.arguments.iter().rev() {
                    let Some(e) = arg.as_expression() else {
                        return err(self.file, span, "spread arguments are not supported yet in the MIR builder");
                    };
                    let (rv, t, r) = self.elem_as(e, elem, elem_repr)?;
                    let v = self.materialise(rv, t, r);
                    let slot = self.slot_temp(elem.clone(), elem_repr, &recv);
                    let call = self.rt_call(
                        "ts_array_unshift_slot",
                        vec![recv.clone()],
                        elem.clone(),
                        elem_repr,
                    );
                    self.emit(StmtKind::Assign(Place::Local(slot), call));
                    self.emit(StmtKind::Assign(Place::Cell(slot), RValue::Use(v)));
                    n += 1;
                }
                let _ = n;
                Ok((RValue::Len(recv), Ty::Num, Repr::Int))
            }
            "pop" | "shift" => {
                // The runtime hands back the payload pointer for an empty
                // array rather than null, and expects the length to have been
                // checked first. That check is what makes the result
                // `T | undefined`, so it happens before the call and not after.
                let helper: &'static str =
                    if prop == "pop" { "ts_array_pop_slot" } else { "ts_array_shift_slot" };
                let out = self.temp(ty.clone(), repr);
                let len = self.into_temp(RValue::Len(recv.clone()), Ty::Num, Repr::Int);
                let have = self.into_temp(
                    RValue::Binary(BinOp::Gt, len, Operand::Const(Const::Int(0))),
                    Ty::Bool,
                    Repr::Int,
                );
                let hit = self.fresh();
                let miss = self.fresh();
                let join = self.fresh();
                self.terminate(Term::If { cond: have, then: hit, else_: miss });

                self.start(hit);
                let slot = self.slot_temp(elem.clone(), elem_repr, &recv);
                let call = self.rt_call(helper, vec![recv], elem.clone(), elem_repr);
                self.emit(StmtKind::Assign(Place::Local(slot), call));
                let got = RValue::Use(Operand::Move(Place::Cell(slot)));
                let (conv, _, _) = self.convert(got, elem.clone(), elem_repr, &ty, repr);
                self.emit(StmtKind::Assign(Place::Local(out), conv));
                self.terminate(Term::Goto(join));

                self.start(miss);
                self.emit(StmtKind::Assign(
                    Place::Local(out),
                    RValue::Use(Operand::Const(Const::Undef)),
                ));
                self.terminate(Term::Goto(join));

                self.start(join);
                Ok((RValue::Use(Operand::Copy(Place::Local(out))), ty, repr))
            }
            "join" => {
                let sep = match c.arguments.first().and_then(|a| a.as_expression()) {
                    Some(e) => {
                        let (rv, t, r) = self.expr_as(e, &Ty::Str, Repr::F64)?;
                        self.materialise(rv, t, r)
                    }
                    None => {
                        let i = self.intern(",");
                        Operand::Const(Const::Str(i))
                    }
                };
                let kind = crate::rt::elem_kind(elem, elem_repr == Repr::Int);
                let rv = self.rt_call(
                    "ts_array_join",
                    vec![recv, sep, Operand::Const(Const::Int(kind as i64))],
                    ty.clone(),
                    repr,
                );
                Ok((rv, ty, repr))
            }
            "reverse" => {
                let rv = self.rt_call("ts_array_reverse", vec![recv.clone()], Ty::Void, Repr::Int);
                self.emit(StmtKind::Eval(rv));
                Ok((RValue::Use(recv), ty, repr))
            }
            "slice" => {
                let zero = Operand::Const(Const::F64(0f64.to_bits()));
                let got = c.arguments.len();
                let params = vec![Ty::Num; got];
                let args = self.args_as(c, &params, &vec![Repr::F64; got])?;
                let from = args.first().cloned().unwrap_or(zero.clone());
                let to = args.get(1).cloned().unwrap_or(zero);
                let rv = self.rt_call(
                    "ts_array_slice",
                    vec![recv, from, to, Operand::Const(Const::Bool(got > 1))],
                    ty.clone(),
                    repr,
                );
                Ok((rv, ty, repr))
            }
            "indexOf" | "lastIndexOf" | "includes" => {
                // A linear scan, inlined: the comparison depends on the element
                // type, which a generic runtime helper would have to branch on.
                let args = self.elem_args(c, elem, elem_repr)?;
                let Some(needle) = args.first().cloned() else {
                    return err(self.file, span, format!("`{prop}` needs a value"));
                };
                let want_index = prop != "includes";
                // The scan accumulates at the type the answer has, not at the
                // type the expression has: `xs?.includes(v)` is a
                // `boolean | undefined`, which is boxed and so a pointer, and
                // seeding that with `false` stored an `i1` into a pointer
                // slot. The chain converts what this hands back.
                let (acc_ty, acc_repr) =
                    if want_index { (Ty::Num, Repr::Int) } else { (Ty::Bool, Repr::Int) };
                let out = self.temp(acc_ty.clone(), acc_repr);
                let seed = if want_index {
                    Operand::Const(Const::Int(-1))
                } else {
                    Operand::Const(Const::Bool(false))
                };
                self.emit(StmtKind::Assign(Place::Local(out), RValue::Use(seed)));

                let idx = self.body.new_temp(Ty::Num, Repr::Int);
                self.emit(StmtKind::Assign(
                    Place::Local(idx),
                    RValue::Use(Operand::Const(Const::Int(0))),
                ));
                let head = self.fresh();
                let body_b = self.fresh();
                let step_b = self.fresh();
                let exit = self.fresh();
                self.terminate(Term::Goto(head));

                self.start(head);
                let len = self.into_temp(RValue::Len(recv.clone()), Ty::Num, Repr::Int);
                let more = self.into_temp(
                    RValue::Binary(BinOp::Lt, Operand::Copy(Place::Local(idx)), len),
                    Ty::Bool,
                    Repr::Int,
                );
                self.terminate(Term::If { cond: more, then: body_b, else_: exit });

                self.start(body_b);
                let Some(base) = recv.local() else {
                    return err(self.file, span, format!("`{prop}` on this expression is not supported yet"));
                };
                let item = self.into_temp(
                    RValue::Load(Place::Index {
                        base,
                        index: Box::new(Operand::Copy(Place::Local(idx))),
                    }),
                    elem.clone(),
                    elem_repr,
                );
                // Strings compare by content, everything else by value.
                let same = if *elem == Ty::Str {
                    self.rt_call(
                        "ts_str_eq",
                        vec![item, needle],
                        Ty::Bool,
                        Repr::Int,
                    )
                } else {
                    RValue::Binary(BinOp::Eq, item, needle)
                };
                let hit_c = self.materialise(same, Ty::Bool, Repr::Int);
                let hit = self.fresh();
                let after = self.fresh();
                self.terminate(Term::If { cond: hit_c, then: hit, else_: after });

                self.start(hit);
                let found = if want_index {
                    Operand::Copy(Place::Local(idx))
                } else {
                    Operand::Const(Const::Bool(true))
                };
                self.emit(StmtKind::Assign(Place::Local(out), RValue::Use(found)));
                // lastIndexOf keeps looking; the others stop at the first hit.
                if prop == "lastIndexOf" {
                    self.terminate(Term::Goto(after));
                } else {
                    self.terminate(Term::Goto(exit));
                }
                self.start(after);
                self.terminate(Term::Goto(step_b));

                self.start(step_b);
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
                let read = RValue::Use(Operand::Copy(Place::Local(out)));
                if acc_ty == ty && acc_repr == repr {
                    return Ok((read, ty, repr));
                }
                return Ok(self.convert(read, acc_ty, acc_repr, &ty, repr));
            }
            "sort" => {
                // With no comparator the runtime uses its own ordering for the
                // element kind, which is why the kind is passed either way.
                let cmp = match c.arguments.first().and_then(|a| a.as_expression()) {
                    Some(e) => {
                        let (rv, t, r) = self.expr(e)?;
                        self.materialise(rv, t, r)
                    }
                    None => Operand::Const(Const::Undef),
                };
                let kind = crate::rt::elem_kind(elem, elem_repr == Repr::Int);
                // What the elements themselves hold, for an array of arrays.
                // A sort with no comparator orders by the string each element
                // converts to, and for an array that is its own elements
                // joined; the runtime cannot work that out because a payload
                // is uniform bytes. -1 for everything else, where every
                // element converts to the same `[object ...]` and comparing
                // them really does answer equal.
                let inner = match elem.inner() {
                    Ty::Array(e) => {
                        let r = self.a.elem_repr(e);
                        crate::rt::elem_kind(e, r == Repr::Int) as i64
                    }
                    _ => -1,
                };
                let rv = self.rt_call(
                    "ts_array_sort",
                    vec![
                        recv.clone(),
                        cmp,
                        Operand::Const(Const::Int(kind as i64)),
                        Operand::Const(Const::Int(inner)),
                    ],
                    Ty::Void,
                    Repr::Int,
                );
                self.emit(StmtKind::Eval(rv));
                Ok((RValue::Use(recv), ty, repr))
            }
            "fill" => {
                let args = self.elem_args(c, elem, elem_repr)?;
                let Some(v) = args.first().cloned() else {
                    return err(self.file, span, "`fill` needs a value");
                };
                let idx = self.body.new_temp(Ty::Num, Repr::Int);
                self.emit(StmtKind::Assign(
                    Place::Local(idx),
                    RValue::Use(Operand::Const(Const::Int(0))),
                ));
                let head = self.fresh();
                let body_b = self.fresh();
                let exit = self.fresh();
                self.terminate(Term::Goto(head));
                self.start(head);
                let len = self.into_temp(RValue::Len(recv.clone()), Ty::Num, Repr::Int);
                let more = self.into_temp(
                    RValue::Binary(BinOp::Lt, Operand::Copy(Place::Local(idx)), len),
                    Ty::Bool,
                    Repr::Int,
                );
                self.terminate(Term::If { cond: more, then: body_b, else_: exit });
                self.start(body_b);
                let Some(base) = recv.local() else {
                    return err(self.file, span, "`fill` on this expression is not supported yet");
                };
                self.emit(StmtKind::Assign(
                    Place::Index {
                        base,
                        index: Box::new(Operand::Copy(Place::Local(idx))),
                    },
                    RValue::Use(v),
                ));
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
                Ok((RValue::Use(recv), ty, repr))
            }
            "concat" => {
                let args = self.args_as(c, std::slice::from_ref(&ty), &[Repr::F64])?;
                let rv = self.rt_call(
                    "ts_array_concat",
                    vec![recv, args[0].clone()],
                    ty.clone(),
                    repr,
                );
                Ok((rv, ty, repr))
            }
            other => err(self.file, 
                span,
                format!("`Array.{other}` is not supported yet in the MIR builder"),
            ),
        }
    }


    /// The callback-taking array methods are inlined loops rather than runtime
    /// calls. The callback is still an indirect call, but the traversal, the
    /// element load and the accumulation are ordinary blocks, which is what
    /// lets the optimiser see through the whole thing.
    fn array_iter(
        &mut self,
        prop: &str,
        recv: Operand,
        elem: &Ty,
        c: &'a CallExpression<'a>,
        ty: Ty,
        repr: Repr,
        span: Span,
    ) -> R<(RValue, Ty, Repr)> {
        let Some(arg) = c.arguments.first().and_then(|a| a.as_expression()) else {
            return err(self.file, span, format!("`Array.{prop}` needs a callback"));
        };
        // reduce takes its seed second, and it is evaluated before the loop.
        let seed = match prop {
            "reduce" | "reduceRight" => match c.arguments.get(1).and_then(|a| a.as_expression()) {
                Some(e) => {
                    let (rv, t, r) = self.expr_as(e, &ty, repr)?;
                    Some(self.materialise(rv, t, r))
                }
                None => return err(self.file, span, "`Array.reduce` without a seed is not supported yet"),
            },
            _ => None,
        };
        // `filter(Boolean)` names the global rather than a value: there is no
        // closure to build, so the loop asks the element for its truth where
        // it would have called one. `Analysis::boolean_preds` is what the
        // checker put the node in, which is what tells it from a `Boolean` a
        // program declared.
        let bare_truth = self.a.boolean_preds.contains(&arg.node_id());
        let cb = if bare_truth {
            Operand::Const(Const::Undef)
        } else {
            let (frv, fty, fr) = self.expr(arg)?;
            self.materialise(frv, fty, fr)
        };

        let Some(base) = recv.local() else {
            return err(self.file, span, format!("`Array.{prop}` on this expression is not supported yet"));
        };
        let elem_ty = if elem.is_num() { Ty::Num } else { elem.clone() };
        // A typed array's element is held at whatever its width reads back as
        // rather than at what the whole program settled on for a `number`, and
        // what `map` and `filter` answer is another typed array of the same
        // width, whose store narrows from a representation its load does not
        // produce. Both ends of that differ from an ordinary array's, so both
        // are asked of the width rather than of the element type.
        let recv_prim = match self.body.locals[base as usize].ty.inner() {
            Ty::TypedArray(p) => Some(*p),
            _ => None,
        };
        let out_prim = match ty.inner() {
            Ty::TypedArray(p) => Some(*p),
            _ => None,
        };
        let elem_repr = match recv_prim {
            Some(p) => p.repr(),
            None => self.elem_r(&elem_ty),
        };
        // A typed array's payload is raw bytes whatever its width, so the
        // element type here is what a stored value is converted *to* and not
        // what the allocation counts: its element operations are null at every
        // width, including the two whose values are counted pointers.
        let out_elem = match out_prim {
            Some(p) => p.elem_ty(),
            None => ty.inner().clone().into_elem().unwrap_or(Ty::Num),
        };
        let out_repr = match out_prim {
            Some(p) => p.store_repr(),
            None => self.elem_r(&out_elem),
        };

        // The result, seeded by what the method produces.
        //
        // A method whose answer is a fixed primitive keeps that type here even
        // where the expression's is optional: `xs?.some(f)` is a
        // `boolean | undefined`, which is boxed and so a pointer, and seeding
        // the accumulator with `false` at that type stored an `i1` into a
        // pointer slot. The chain converts what this hands back, so the
        // narrower type is the right one to accumulate in.
        let (acc_ty, acc_repr) = match prop {
            "some" | "every" => (Ty::Bool, Repr::Int),
            "findIndex" | "findLastIndex" => (Ty::Num, Repr::Int),
            _ => (ty.clone(), repr),
        };
        let out = self.temp(acc_ty.clone(), acc_repr);
        match prop {
            "map" | "filter" => {
                let len = self.into_temp(RValue::Len(recv.clone()), Ty::Num, Repr::Int);
                // A typed array is fixed length, so `filter` fills one of the
                // receiver's length and cuts it back to what it kept. An
                // ordinary array grows a slot at a time and starts empty.
                let cap = if prop == "map" || out_prim.is_some() {
                    len
                } else {
                    Operand::Const(Const::Int(0))
                };
                let size = match out_prim {
                    Some(p) => p.size(),
                    None => out_elem.layout(out_repr).0 as i64,
                };
                // A payload of raw bytes releases nothing, which is what
                // `Ty::Num` spells here: a `BigInt64Array` holds eight bytes
                // an element and not eight bytes of pointer.
                let ops = if out_prim.is_some() { Ty::Num } else { out_elem.clone() };
                let rv = self.rt_call(
                    "ts_array_new",
                    vec![
                        Operand::Const(Const::Int(size)),
                        cap,
                        elem_ops_operand(&ops),
                    ],
                    ty.clone(),
                    repr,
                );
                self.emit(StmtKind::Assign(Place::Local(out), rv));
            }
            "reduce" | "reduceRight" => {
                self.emit(StmtKind::Assign(
                    Place::Local(out),
                    RValue::Use(seed.expect("reduce has a seed")),
                ));
            }
            "some" | "every" => {
                self.emit(StmtKind::Assign(
                    Place::Local(out),
                    RValue::Use(Operand::Const(Const::Bool(prop == "every"))),
                ));
            }
            "findIndex" | "findLastIndex" => {
                self.emit(StmtKind::Assign(
                    Place::Local(out),
                    RValue::Use(Operand::Const(Const::Int(-1))),
                ));
            }
            "find" | "findLast" => {
                self.emit(StmtKind::Assign(
                    Place::Local(out),
                    RValue::Use(Operand::Const(Const::Undef)),
                ));
            }
            "forEach" => {}
            other => {
                return err(self.file, 
                    span,
                    format!("`Array.{other}` is not supported yet in the MIR builder"),
                )
            }
        }

        // `filter` over a typed array writes at a running count rather than
        // pushing, because the array it is filling is already its full length.
        let kept = self.body.new_temp(Ty::Num, Repr::Int);
        if out_prim.is_some() && prop == "filter" {
            self.emit(StmtKind::Assign(
                Place::Local(kept),
                RValue::Use(Operand::Const(Const::Int(0))),
            ));
        }

        // The three that walk from the end. Only the start, the test and the
        // step differ, so they share everything between.
        let backward = matches!(prop, "findLast" | "findLastIndex" | "reduceRight");
        let idx = self.body.new_temp(Ty::Num, Repr::Int);
        let start = if backward {
            let len = self.into_temp(RValue::Len(recv.clone()), Ty::Num, Repr::Int);
            self.into_temp(
                RValue::Binary(BinOp::Sub, len, Operand::Const(Const::Int(1))),
                Ty::Num,
                Repr::Int,
            )
        } else {
            Operand::Const(Const::Int(0))
        };
        self.emit(StmtKind::Assign(Place::Local(idx), RValue::Use(start)));
        let head = self.fresh();
        let body_b = self.fresh();
        let step_b = self.fresh();
        let exit = self.fresh();
        self.terminate(Term::Goto(head));

        self.start(head);
        let more = if backward {
            self.into_temp(
                RValue::Binary(
                    BinOp::Ge,
                    Operand::Copy(Place::Local(idx)),
                    Operand::Const(Const::Int(0)),
                ),
                Ty::Bool,
                Repr::Int,
            )
        } else {
            let len = self.into_temp(RValue::Len(recv), Ty::Num, Repr::Int);
            self.into_temp(
                RValue::Binary(BinOp::Lt, Operand::Copy(Place::Local(idx)), len),
                Ty::Bool,
                Repr::Int,
            )
        };
        self.terminate(Term::If { cond: more, then: body_b, else_: exit });

        self.start(body_b);
        let load = RValue::Load(Place::Index {
            base,
            index: Box::new(Operand::Copy(Place::Local(idx))),
        });
        let (load, item_ty, item_repr) = match recv_prim {
            Some(p) => self.elem_after_load(p, load),
            None => (load, elem_ty.clone(), elem_repr),
        };
        let item = self.into_temp(load, item_ty, item_repr);
        let arg_item = self.coerce(item.clone(), elem_ty.clone(), elem_repr, Repr::F64);
        let index_arg = self.coerce(
            Operand::Copy(Place::Local(idx)),
            Ty::Num,
            Repr::Int,
            Repr::F64,
        );

        let call_args = match prop {
            // The index is the third argument, and leaving it off is what made
            // `[1, 2, 3].reduce((acc, v, i) => acc + v * i, 0)` answer 0 here
            // against node's 8: the callback read a parameter nothing had
            // written. Every other method on this loop already passes one more
            // argument than a one-parameter callback declares.
            "reduce" | "reduceRight" => {
                vec![Operand::Copy(Place::Local(out)), arg_item, index_arg]
            }
            _ => vec![arg_item, index_arg],
        };
        let cb_ret = match prop {
            // A typed array's `map` answers one of the same width, so what the
            // callback returns is a `number` rather than the element type of an
            // array that has none.
            "map" if out_prim.is_some() => out_elem.clone(),
            "map" => ty.inner().clone().into_elem().unwrap_or(Ty::Num),
            "reduce" | "reduceRight" => ty.clone(),
            "forEach" => Ty::Void,
            _ => Ty::Bool,
        };
        let _ = &cb_ret;
        let rv = if bare_truth {
            let t = self.truthy(item.clone(), &elem_ty);
            RValue::Use(t)
        } else {
            let callee = Callee::Closure(cb);
            self.indirect_call(callee, call_args, cb_ret.clone(), Repr::F64)
        };

        match prop {
            "map" => {
                let (conv, ct, cr) = self.convert(rv, cb_ret, Repr::F64, &out_elem, out_repr);
                let v = self.materialise(conv, ct, cr);
                self.emit(StmtKind::Assign(
                    Place::Index {
                        base: out,
                        index: Box::new(Operand::Copy(Place::Local(idx))),
                    },
                    RValue::Use(v),
                ));
            }
            "reduce" | "reduceRight" => {
                self.emit(StmtKind::Assign(Place::Local(out), rv));
            }
            "forEach" => {
                self.emit(StmtKind::Eval(rv));
            }
            _ => {
                let keep = self.materialise(rv, Ty::Bool, Repr::Int);
                let hit = self.fresh();
                let after = self.fresh();
                match prop {
                    "every" => self.terminate(Term::If { cond: keep, then: after, else_: hit }),
                    _ => self.terminate(Term::If { cond: keep, then: hit, else_: after }),
                }
                self.start(hit);
                match prop {
                    // A typed array is already its full length, so the kept
                    // element goes at the running count and the array is cut
                    // back at the end. Pushing would write at the element
                    // representation rather than at the payload width, which
                    // is eight bytes into a `Float32Array`'s four.
                    "filter" if out_prim.is_some() => {
                        self.emit(StmtKind::Assign(
                            Place::Index {
                                base: out,
                                index: Box::new(Operand::Copy(Place::Local(kept))),
                            },
                            RValue::Use(item),
                        ));
                        self.emit(StmtKind::Assign(
                            Place::Local(kept),
                            RValue::Binary(
                                BinOp::Add,
                                Operand::Copy(Place::Local(kept)),
                                Operand::Const(Const::Int(1)),
                            ),
                        ));
                        self.terminate(Term::Goto(after));
                    }
                    "filter" => {
                        let slot = self.slot_temp(
                            elem_ty.clone(),
                            elem_repr,
                            &Operand::Copy(Place::Local(out)),
                        );
                        let call = self.rt_call(
                            "ts_array_push_slot",
                            vec![Operand::Copy(Place::Local(out))],
                            elem_ty,
                            elem_repr,
                        );
                        self.emit(StmtKind::Assign(Place::Local(slot), call));
                        self.emit(StmtKind::Assign(Place::Cell(slot), RValue::Use(item)));
                        self.terminate(Term::Goto(after));
                    }
                    "some" | "every" => {
                        self.emit(StmtKind::Assign(
                            Place::Local(out),
                            RValue::Use(Operand::Const(Const::Bool(prop == "some"))),
                        ));
                        self.terminate(Term::Goto(exit));
                    }
                    "find" | "findLast" => {
                        // find stops at the first hit and yields the element.
                        let (widened, _, _) = self.convert(
                            RValue::Use(item),
                            elem_ty,
                            elem_repr,
                            &ty,
                            repr,
                        );
                        self.emit(StmtKind::Assign(Place::Local(out), widened));
                        self.terminate(Term::Goto(exit));
                    }
                    _ => {
                        // findIndex stops at the first hit.
                        self.emit(StmtKind::Assign(
                            Place::Local(out),
                            RValue::Use(Operand::Copy(Place::Local(idx))),
                        ));
                        self.terminate(Term::Goto(exit));
                    }
                }
                self.start(after);
            }
        }
        self.terminate(Term::Goto(step_b));

        self.start(step_b);
        self.emit(StmtKind::Assign(
            Place::Local(idx),
            RValue::Binary(
                BinOp::Add,
                Operand::Copy(Place::Local(idx)),
                Operand::Const(Const::Int(if backward { -1 } else { 1 })),
            ),
        ));
        self.terminate(Term::Goto(head));

        self.start(exit);
        // What `filter` kept, which is the array's length now that the loop
        // has finished counting.
        if out_prim.is_some() && prop == "filter" {
            let cut = self.rt_call(
                "ts_bytes_truncate",
                vec![Operand::Copy(Place::Local(out)), Operand::Copy(Place::Local(kept))],
                Ty::Void,
                Repr::Int,
            );
            self.emit(StmtKind::Eval(cut));
        }
        if ty == Ty::Void {
            // `forEach` produces nothing, and the accumulator was never
            // written. Reading it back emits a load of void, which the LLVM
            // verifier rejects.
            return Ok((RValue::Use(Operand::Const(Const::Undef)), ty, repr));
        }
        let read = RValue::Use(Operand::Copy(Place::Local(out)));
        if acc_ty == ty && acc_repr == repr {
            return Ok((read, ty, repr));
        }
        Ok(self.convert(read, acc_ty, acc_repr, &ty, repr))
    }
}

impl<'a> Builder<'a> {
    /// Every element of an array appended to another, as the loop it means.
    ///
    /// This is what a spread whose length is not known here comes to, both in
    /// `out.push(...xs)` and in the array a rest parameter collects. The
    /// source is walked by index rather than concatenated, because the
    /// receiver grows in place and a fresh array would be a different object.
    ///
    /// Each element is read and stored the way one written out by hand is, so
    /// the counting is the one `rc.rs` already inserts for a store.
    pub(in crate::build) fn append_spread(
        &mut self,
        src: &'a Expression<'a>,
        recv: &Operand,
        elem: &Ty,
        elem_repr: Repr,
        span: Span,
    ) -> R<()> {
        let (rv, sty, sr) = self.expr(src)?;
        let Some(selem) = sty.inner().clone().into_elem() else {
            return err(self.file, span, "a spread of this is not an array");
        };
        let from = self.materialise(rv, sty, sr);
        let Some(base) = from.local() else {
            return err(self.file, span, "this spread needs its array in a local");
        };
        let selem_repr = self.elem_r(&selem);
        let idx = self.body.new_temp(Ty::Num, Repr::Int);
        self.emit(StmtKind::Assign(
            Place::Local(idx),
            RValue::Use(Operand::Const(Const::Int(0))),
        ));
        let head = self.fresh();
        let body_b = self.fresh();
        let exit = self.fresh();
        self.terminate(Term::Goto(head));

        self.start(head);
        let len = self.into_temp(RValue::Len(from.clone()), Ty::Num, Repr::Int);
        let more = self.into_temp(
            RValue::Binary(BinOp::Lt, Operand::Copy(Place::Local(idx)), len),
            Ty::Bool,
            Repr::Int,
        );
        self.terminate(Term::If { cond: more, then: body_b, else_: exit });

        self.start(body_b);
        let item = self.into_temp(
            RValue::Load(Place::Index {
                base,
                index: Box::new(Operand::Copy(Place::Local(idx))),
            }),
            selem.clone(),
            selem_repr,
        );
        let (rv, t, r) =
            self.convert(RValue::Use(item), selem, selem_repr, elem, elem_repr);
        let v = self.materialise(rv, t, r);
        let slot = self.slot_temp(elem.clone(), elem_repr, recv);
        let call =
            self.rt_call("ts_array_push_slot", vec![recv.clone()], elem.clone(), elem_repr);
        self.emit(StmtKind::Assign(Place::Local(slot), call));
        self.emit(StmtKind::Assign(Place::Cell(slot), RValue::Use(v)));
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
        Ok(())
    }
}

/// Every `Array.prototype` member the table marks `Custom`.
///
/// One entry rather than nineteen, because the lowering is one `match` over a
/// receiver that has already been evaluated: splitting it would mean nineteen
/// copies of that preamble.
pub fn method<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let recv = cx.receiver(b)?;
    let elem = crate::api::elem_of(&cx.recv_ty);
    b.array_method(cx.name(), recv, &elem, cx.call, cx.ty, cx.repr, cx.span)
}
