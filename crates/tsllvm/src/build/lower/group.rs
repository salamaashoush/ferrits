//! The task group `Promise.all` over spawned work lowers to.

use std::sync::Arc;
use super::super::*;

impl<'a> Builder<'a> {
    /// `taskGroup<T>(async (group) => { ... })`.
    ///
    /// A scope that owns the tasks started inside it. Built as a coroutine of
    /// its own rather than lowered in place, because leaving the scope has to
    /// wait and there is nowhere in the caller to wait: the caller has an
    /// `await` in front of this and expects a promise back.
    ///
    /// The body is hand-built the way `then`'s is, and everything after that is
    /// the ordinary pipeline.
    pub(in crate::build) fn task_group(&mut self, c: &'a CallExpression<'a>, ty: Ty, repr: Repr) -> R<(RValue, Ty, Repr)> {
        let Ty::Promise(results) = ty.inner().clone() else {
            return err(self.file, c.span, "`taskGroup` answers with a promise");
        };
        let results = Arc::unwrap_or_clone(results);
        let Ty::Array(elem) = results.inner().clone() else {
            return err(self.file, c.span, "`taskGroup` answers with an array of results");
        };
        let cb_ty = Ty::Fn(Arc::new(crate::ty::FnTy::new(
            vec![Ty::Group(Arc::clone(&elem))],
            Ty::Promise(Arc::new(results.clone())),
        )));
        let Some(cb_e) = c.arguments.first().and_then(|a| a.as_expression()) else {
            return err(self.file, c.span, "`taskGroup` needs a body");
        };
        let (crv, ct, cr) = self.expr(cb_e)?;
        let callback = self.materialise(crv, ct, cr);

        let frame_idx = self.frames.len() as u32;
        self.frames.push(vec![FrameSlot { ll: "ptr", ty: cb_ty.clone(), cell: false, env: None }]);
        let name = format!("ts.taskgroup.{frame_idx}");

        let saved = self.swap_out();
        let built = self.task_group_body(&name, frame_idx, &cb_ty, &elem, &results);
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
            return err(self.file, c.span, "the task group frame needs a local");
        };
        self.emit(StmtKind::Assign(
            Place::Field { base: fr_l, index: 0, owner: FieldOwner::Frame(frame_idx) },
            RValue::Use(callback),
        ));
        self.used_rt.insert("ts_spawn");
        let call = self.rt_call(
            "ts_spawn",
            vec![
                Operand::Const(Const::FnRef(format!("{name}.body"))),
                fr,
                Operand::Const(Const::FnRef(format!("ts.drop.Frame.{frame_idx}"))),
                Operand::Const(Const::ValueOps(results)),
            ],
            ty.clone(),
            Repr::F64,
        );
        Ok((call, ty, repr))
    }

    /// Make the group, run the body, wait for what it started.
    ///
    /// The group is a local, so it is live across the `await` and `coro::split`
    /// spills it into the frame like anything else. That is what makes the
    /// frame's release the thing that cancels an abandoned group: a task that
    /// is never resumed still releases what it was holding.
    fn task_group_body(
        &mut self,
        name: &str,
        frame: u32,
        cb_ty: &Ty,
        elem: &Ty,
        results: &Ty,
    ) -> R<Body> {
        self.body = Body::new(format!("{name}.body"), (results.clone(), Repr::F64));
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

        let cb = self.body.new_local(cb_ty.clone(), Repr::F64, Some("body".into()));
        self.emit(StmtKind::Assign(
            Place::Local(cb),
            RValue::Load(Place::Field { base: fr, index: 0, owner: FieldOwner::Frame(frame) }),
        ));

        let gty = Ty::Group(Arc::new(elem.clone()));
        let gnew = self.rt_call(
            "ts_group_new",
            vec![Operand::Const(Const::ElemOps(elem.clone()))],
            gty.clone(),
            Repr::F64,
        );
        let g = self.body.new_local(gty, Repr::F64, Some("group".into()));
        self.emit(StmtKind::Assign(Place::Local(g), gnew));

        // Where an exception leaving the body goes: cancel what the group
        // started, wait for it, and carry on outwards with the exception that
        // got here rather than whatever a cancelled child threw.
        let pad = self.body.new_block();
        self.body.blocks[pad as usize].catches = true;
        self.unwind.push(pad);

        let pty = Ty::Promise(Arc::new(results.clone()));
        let ran = self.closure_call(
            Callee::Closure(Operand::Copy(Place::Local(cb))),
            vec![Operand::Copy(Place::Local(g))],
            1,
            pty.clone(),
            Repr::F64,
        );
        let p = self.materialise(ran, pty, Repr::F64);
        let pr = self.elem_r(results);
        let (rv, rt, rr) = self.await_value(p, results.clone(), pr)?;
        let answer = self.materialise(rv, rt, rr);
        // Leaving the scope waits, and raises the first child that failed.
        let join = self.rt_call("ts_group_join", vec![Operand::Copy(Place::Local(g))], Ty::Void, Repr::Int);
        self.emit(StmtKind::Eval(join));
        self.unwind.pop();
        self.terminate(Term::Return(Some(answer)));

        self.start(pad);
        let err_ty = Ty::Class("Error".into());
        let exc = self.rt_call("ts_current_exc", vec![], err_ty.clone(), Repr::F64);
        let e = self.into_temp(exc, err_ty, Repr::F64);
        let abandon =
            self.rt_call("ts_group_abandon", vec![Operand::Copy(Place::Local(g))], Ty::Void, Repr::Int);
        self.emit(StmtKind::Eval(abandon));
        let unwind = self.unwind_target();
        self.terminate(Term::Throw { value: e, unwind });

        Ok(std::mem::replace(&mut self.body, Body::new(String::new(), (Ty::Void, Repr::Int))))
    }
}
