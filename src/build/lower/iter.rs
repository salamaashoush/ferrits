//! `next` on an iterator, a generator and an async generator.

use super::super::*;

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
