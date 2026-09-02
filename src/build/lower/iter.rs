//! `next` on an iterator, a generator and an async generator.

use super::super::*;
use super::Cx;

impl<'a> Builder<'a> {
    /// `it.next()` yields `{ done, value }`. The runtime hands back the slot
    /// the cursor sits on, or null once it has run out, so which of the two it
    /// is decides both fields.
    /// One step of a generator, as the `{ value, done }` object JavaScript
    /// hands back.
    ///
    /// Unlike an iterator, which walks a snapshot the runtime already built,
    /// this runs the program's own code up to the next `yield`. The value
    /// comes back as raw bits because one helper serves every yielded type.
    pub(in crate::build) fn gen_next(&mut self, recv: Operand, elem: Ty, ty: Ty, span: Span) -> R<(RValue, Ty, Repr)> {
        let Ty::Shape(idx) = ty.inner().clone() else {
            return err(self.file, span, "a generator result needs an object type");
        };
        let Some(shape) = self.a.shapes.get(idx as usize).cloned() else {
            return err(self.file, span, "unknown object layout");
        };
        let call = self.rt_call("ts_gen_next", vec![recv.clone()], Ty::Bool, Repr::Int);
        let got = self.into_temp(call, Ty::Bool, Repr::Int);
        let done = self.into_temp(
            RValue::Unary(UnOp::Not, got.clone()),
            Ty::Bool,
            Repr::Int,
        );

        let vty = elem.clone().opt();
        let value = self.temp(vty.clone(), Repr::F64);
        let some = self.fresh();
        let fin = self.fresh();
        let join = self.fresh();
        self.terminate(Term::If { cond: got, then: some, else_: fin });

        self.start(some);
        let bits = self.into_temp(
            self.rt_call_args("ts_gen_value", vec![recv]),
            Ty::Num,
            Repr::Int,
        );
        self.used_rt.insert("ts_gen_value");
        let raw = self.into_temp(RValue::FromBits(bits, elem.clone()), elem.clone(), Repr::F64);
        let (conv, _, _) = self.convert(RValue::Use(raw), elem, Repr::F64, &vty, Repr::F64);
        self.emit(StmtKind::Assign(Place::Local(value), conv));
        self.terminate(Term::Goto(join));

        self.start(fin);
        self.emit(StmtKind::Assign(
            Place::Local(value),
            RValue::Use(Operand::Const(Const::Undef)),
        ));
        self.terminate(Term::Goto(join));

        self.start(join);
        let fields: Vec<Operand> = shape
            .fields
            .iter()
            .map(|f| {
                if f.name == "done" {
                    done.clone()
                } else {
                    Operand::Copy(Place::Local(value))
                }
            })
            .collect();
        Ok((RValue::Object { shape: idx, fields, present: u32::MAX, spread: Vec::new() }, ty, Repr::F64))
    }

    /// `it.next()` on an async generator: `Promise<{ value, done }>`.
    ///
    /// The step itself is a promise, and the `{ value, done }` object cannot
    /// be built until it settles, which may be several turns away. So this is
    /// a reaction on the step promise, hand-built the way `then` is: there is
    /// no source for it, and everything after it is the ordinary coroutine
    /// pipeline.
    pub(in crate::build) fn agen_next(
        &mut self,
        recv: Operand,
        elem: Ty,
        ty: Ty,
        repr: Repr,
        span: Span,
        step: StepPair,
    ) -> R<(RValue, Ty, Repr)> {
        let Ty::Promise(result) = ty.inner().clone() else {
            return err(self.file, span, "`next` on an async generator answers with a promise");
        };
        let result = *result;
        let Ty::Shape(idx) = result.inner().clone() else {
            return err(self.file, span, "an async generator result needs an object type");
        };
        let step_ty = Ty::Promise(Box::new(elem.clone()));
        let next = self.rt_call(step.next, vec![recv], step_ty.clone(), Repr::F64);
        let next = self.materialise(next, step_ty.clone(), Repr::F64);
        self.used_rt.insert(step.next);

        let frame_idx = self.frames.len() as u32;
        self.frames.push(vec![FrameSlot { ll: "ptr", ty: step_ty.clone(), cell: false }]);
        let name = format!("ts.agen.step.{frame_idx}");

        let saved = self.swap_out();
        let built = self.agen_next_body(&name, frame_idx, &step_ty, &elem, &result, idx, step);
        self.swap_in(saved);
        self.extra.push(built?);

        let fr = self.into_temp(
            RValue::Call {
                func: Callee::Runtime("ts_alloc"),
                args: vec![Operand::Const(Const::FrameSize(frame_idx))],
            },
            Ty::Undef,
            Repr::F64,
        );
        self.used_rt.insert("ts_alloc");
        let Some(fr_l) = fr.local() else {
            return err(self.file, span, "the step frame needs a local");
        };
        self.emit(StmtKind::Assign(
            Place::Field { base: fr_l, index: 0, owner: FieldOwner::Frame(frame_idx) },
            RValue::Use(next),
        ));
        let src = self.into_temp(
            RValue::Load(Place::Field { base: fr_l, index: 0, owner: FieldOwner::Frame(frame_idx) }),
            step_ty,
            Repr::F64,
        );
        self.used_rt.insert("ts_spawn_reaction");
        let call = self.rt_call(
            "ts_spawn_reaction",
            vec![
                Operand::Const(Const::FnRef(format!("{name}.body"))),
                fr,
                Operand::Const(Const::FnRef(format!("ts.drop.Frame.{frame_idx}"))),
                Operand::Const(Const::ElemOps(result)),
                src,
            ],
            ty.clone(),
            Repr::F64,
        );
        Ok((call, ty, repr))
    }

    /// Await the step, then build what `next()` answers with.
    fn agen_next_body(
        &mut self,
        name: &str,
        frame: u32,
        step_ty: &Ty,
        elem: &Ty,
        result: &Ty,
        shape_idx: u32,
        step: StepPair,
    ) -> R<Body> {
        let Some(shape) = self.a.shapes.get(shape_idx as usize).cloned() else {
            return err(self.file, Span::default(), "unknown object layout");
        };
        self.body = Body::new(format!("{name}.body"), (result.clone(), Repr::F64));
        self.body.is_async = true;
        self.body.coroutine = Some(Coroutine { frame, param_lls: vec!["ptr"], state_slot: None });
        self.vars.clear();
        self.loops.clear();
        self.labels.clear();
        self.unwind.clear();
        self.unwind_entry.clear();
        self.cleanups.clear();

        let fr = self.body.new_local(Ty::Undef, Repr::F64, Some("frame".into()));
        self.body.params.push(fr);
        let entry = self.fresh();
        self.reachable.clear();
        self.start_entry(entry);

        let p = self.body.new_local(step_ty.clone(), Repr::F64, Some("step".into()));
        self.emit(StmtKind::Assign(
            Place::Local(p),
            RValue::Load(Place::Field { base: fr, index: 0, owner: FieldOwner::Frame(frame) }),
        ));

        let bits = self.body.new_temp(Ty::Num, Repr::Int);
        let after = self.fresh();
        let unwind = self.unwind_target();
        self.terminate(Term::Await {
            promise: Operand::Copy(Place::Local(p)),
            dest: Some(Place::Local(bits)),
            ret: after,
            unwind,
        });

        self.start(after);
        let done = self.into_temp(
            self.rt_call_args(step.done, vec![Operand::Copy(Place::Local(p))]),
            Ty::Bool,
            Repr::Int,
        );
        self.used_rt.insert(step.done);
        let vty = elem.clone().opt();
        let value = self.temp(vty.clone(), Repr::F64);
        let some = self.fresh();
        let fin = self.fresh();
        let join = self.fresh();
        self.terminate(Term::If { cond: done.clone(), then: fin, else_: some });

        self.start(some);
        let raw = self.into_temp(
            RValue::FromBits(Operand::Copy(Place::Local(bits)), elem.clone()),
            elem.clone(),
            Repr::F64,
        );
        let (conv, _, _) = self.convert(RValue::Use(raw), elem.clone(), Repr::F64, &vty, Repr::F64);
        self.emit(StmtKind::Assign(Place::Local(value), conv));
        self.terminate(Term::Goto(join));

        self.start(fin);
        self.emit(StmtKind::Assign(
            Place::Local(value),
            RValue::Use(Operand::Const(Const::Undef)),
        ));
        self.terminate(Term::Goto(join));

        self.start(join);
        let fields: Vec<Operand> = shape
            .fields
            .iter()
            .map(|f| {
                if f.name == "done" {
                    done.clone()
                } else {
                    Operand::Copy(Place::Local(value))
                }
            })
            .collect();
        let obj = self.into_temp(RValue::Object { shape: shape_idx, fields, present: u32::MAX, spread: Vec::new() }, result.clone(), Repr::F64);
        self.terminate(Term::Return(Some(obj)));
        Ok(std::mem::replace(&mut self.body, Body::new(String::new(), (Ty::Void, Repr::Int))))
    }

    pub(in crate::build) fn iter_next(&mut self, recv: Operand, elem: Ty, ty: Ty, span: Span) -> R<(RValue, Ty, Repr)> {
        let Ty::Shape(idx) = ty.inner().clone() else {
            return err(self.file, span, "an iterator result needs an object type");
        };
        let Some(shape) = self.a.shapes.get(idx as usize).cloned() else {
            return err(self.file, span, "unknown object layout");
        };
        // The payload is one eight-byte slot whatever it holds, which is what
        // lets one helper serve every element type.
        let slot = self.slot_temp(elem.clone(), Repr::F64, &recv);
        let call = self.rt_call("ts_iter_next_slot", vec![recv], elem.clone(), Repr::F64);
        self.emit(StmtKind::Assign(Place::Local(slot), call));
        let done = self.into_temp(
            RValue::Binary(
                BinOp::Eq,
                Operand::Copy(Place::Local(slot)),
                Operand::Const(Const::Undef),
            ),
            Ty::Bool,
            Repr::Int,
        );

        let vty = elem.clone().opt();
        let value = self.temp(vty.clone(), Repr::F64);
        let some = self.fresh();
        let fin = self.fresh();
        let join = self.fresh();
        self.terminate(Term::If { cond: done.clone(), then: fin, else_: some });

        self.start(some);
        let raw = self.into_temp(RValue::Load(Place::Cell(slot)), elem.clone(), Repr::F64);
        let (conv, _, _) = self.convert(RValue::Use(raw), elem, Repr::F64, &vty, Repr::F64);
        self.emit(StmtKind::Assign(Place::Local(value), conv));
        self.terminate(Term::Goto(join));

        self.start(fin);
        self.emit(StmtKind::Assign(
            Place::Local(value),
            RValue::Use(Operand::Const(Const::Undef)),
        ));
        self.terminate(Term::Goto(join));

        self.start(join);
        let fields: Vec<Operand> = shape
            .fields
            .iter()
            .map(|f| {
                if f.name == "done" {
                    done.clone()
                } else {
                    Operand::Copy(Place::Local(value))
                }
            })
            .collect();
        Ok((RValue::Object { shape: idx, fields, present: u32::MAX, spread: Vec::new() }, ty, Repr::F64))
    }
}

impl<'a> Builder<'a> {
    /// `it.flatMap(f)`, which is the receiver's elements mapped and then one
    /// level flattened, exactly as an array's is.
    ///
    /// Not a stage in `fuse.rs`, and the reason is what a stage is: every one
    /// of those is a step inside one loop, and this one produces a list per
    /// element, which is a loop of its own. So the snapshot is taken, the
    /// array method does the work, and the answer goes back behind a cursor.
    /// What that costs is that a `take` after it stops the walk rather than
    /// the callbacks, which `ROADMAP.md` names.
    pub(in crate::build) fn iter_flat_map(
        &mut self,
        recv: Operand,
        elem: &Ty,
        c: &'a CallExpression<'a>,
        ty: Ty,
        repr: Repr,
        span: Span,
    ) -> R<(RValue, Ty, Repr)> {
        let prop = match &c.callee {
            Expression::StaticMemberExpression(m) => m.property.name.as_str(),
            _ => "flatMap",
        };
        if prop != "flatMap" {
            return err(
                self.file,
                span,
                format!(
                    "`{prop}` on an iterator needs its argument written at the call: \
                     a chain is planned before the receiver is built, and this one \
                     could not be"
                ),
            );
        }
        let arr = Ty::Array(Box::new(elem.clone()));
        let rv = self.rt_call("ts_iter_rest", vec![recv], arr.clone(), Repr::F64);
        let items = self.materialise(rv, arr, Repr::F64);
        let out_elem = crate::api::elem_of(&ty);
        let flat = Ty::Array(Box::new(out_elem));
        let (rv, _, _) = self.array_method("flatMap", items, elem, c, flat.clone(), repr, span)?;
        let out = self.materialise(rv, flat, repr);
        let rv = self.rt_call("ts_iter_new", vec![out], ty.clone(), repr);
        Ok((rv, ty, repr))
    }
}

/// Every helper the table names, which is reached only where the chain could
/// not be planned before the receiver was lowered.
///
/// `fuse.rs` is where these actually are: `fusable` runs at the top of
/// `method_call`, ahead of the receiver, because building the receiver is what
/// would have emitted the first loop. What lands here is a call whose count or
/// callback is not an expression written at it, such as one spread in.
pub fn helper<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    err(
        b.file,
        cx.span,
        format!(
            "`{}` on an iterator needs its argument written at the call: a chain is \
             planned before the receiver is built, and this one could not be",
            cx.name()
        ),
    )
}

/// `Iterator.concat(a, b, ...)` and `Iterator.from(x)`.
///
/// An `Iter` here is a snapshot the runtime already built over a dense array,
/// which `src/api/iterator.rs` explains and which is what makes a chain over
/// one a single walk. So concatenation is the arrays joined and one snapshot
/// taken, rather than a cursor per source with a switch between them.
///
/// That is eager where the specification is lazy: `Iterator.concat` there does
/// not ask the second argument for its iterator until the first runs out. The
/// difference is observable only for a source whose iteration has an effect,
/// and this compiler has none: every iterable it accepts here is already a
/// materialised array. Where that stops being true this has to become a
/// cursor, and the note is here rather than in a commit message for that
/// reason.
pub fn concat<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let Ty::Iter(elem) = cx.ty.inner().clone() else {
        return err(b.file, cx.span, "`Iterator.concat` answers an iterator");
    };
    let arr = Ty::Array(elem);
    let mut acc: Option<Operand> = None;
    for a in &cx.call.arguments {
        let Some(e) = a.as_expression() else {
            return err(b.file, cx.span, "`Iterator.concat` takes no spread");
        };
        let next = b.as_source_array(e, &arr)?;
        acc = Some(match acc {
            None => next,
            Some(so_far) => {
                let rv = b.rt_call("ts_array_concat", vec![so_far, next], arr.clone(), Repr::F64);
                b.into_temp(rv, arr.clone(), Repr::F64)
            }
        });
    }
    // No arguments is the empty iterator, which is an empty array snapshotted
    // rather than a case of its own.
    let source = match acc {
        Some(o) => o,
        None => {
            let er = b.elem_r(elem_of(&arr));
            let (size, _) = elem_of(&arr).layout(er);
            let rv = b.rt_call(
                "ts_array_new",
                vec![
                    Operand::Const(Const::Int(size as i64)),
                    Operand::Const(Const::Int(0)),
                    elem_ops_operand(elem_of(&arr)),
                ],
                arr.clone(),
                Repr::F64,
            );
            b.into_temp(rv, arr.clone(), Repr::F64)
        }
    };
    let rv = b.rt_call("ts_iter_new", vec![source], cx.ty.clone(), cx.repr);
    Ok((rv, cx.ty, cx.repr))
}

/// `Iterator.from(x)`, the entry point to the helpers.
///
/// An array is snapshotted and an iterator is already one, so the second case
/// is the identity. node wraps a foreign iterator in an `Iterator` instance so
/// the helpers reach it; here every iterator is the same type and already has
/// them.
pub fn from<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let Some(e) = cx.call.arguments.first().and_then(|a| a.as_expression()) else {
        return err(b.file, cx.span, "`Iterator.from` needs an iterable");
    };
    let (rv, t, r) = b.expr(e)?;
    if matches!(t.inner(), Ty::Iter(_)) {
        return Ok((rv, t, r));
    }
    let Ty::Iter(elem) = cx.ty.inner().clone() else {
        return err(b.file, cx.span, "`Iterator.from` answers an iterator");
    };
    let arr = Ty::Array(elem);
    let (rv, t, r) = b.convert(rv, t, r, &arr, Repr::F64);
    let source = b.materialise(rv, t, r);
    let rv = b.rt_call("ts_iter_new", vec![source], cx.ty.clone(), cx.repr);
    Ok((rv, cx.ty, cx.repr))
}

impl<'a> Builder<'a> {
    /// One argument of `Iterator.concat`, as the dense array a snapshot is
    /// taken over.
    ///
    /// An array is already one. An iterator is not, and converting it as if it
    /// were produced IR that built and then exited without a word: what a
    /// snapshot holds is its items and a cursor, so what a concatenation wants
    /// is the part it has not walked yet, which is `ts_iter_rest`. That also
    /// gives the specification's behaviour for a partly consumed source, the
    /// elements already taken not appearing again.
    fn as_source_array(
        &mut self,
        e: &'a Expression<'a>,
        arr: &Ty,
    ) -> R<Operand> {
        let (rv, t, r) = self.expr(e)?;
        if matches!(t.inner(), Ty::Iter(_)) {
            let it = self.materialise(rv, t, r);
            let rest = self.rt_call("ts_iter_rest", vec![it], arr.clone(), Repr::F64);
            return Ok(self.into_temp(rest, arr.clone(), Repr::F64));
        }
        let (rv, t, r) = self.convert(rv, t, r, arr, Repr::F64);
        Ok(self.materialise(rv, t, r))
    }
}

/// The element of an array type, for the two above.
fn elem_of(t: &Ty) -> &Ty {
    match t {
        Ty::Array(e) => e,
        other => other,
    }
}
