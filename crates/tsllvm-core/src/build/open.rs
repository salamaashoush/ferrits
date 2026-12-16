//! What a value has that its type does not declare: the writes that put a
//! property there under a name only the run knows, and the copies that carry
//! one value's into another.
//!
//! A layout the program reads out of a document is `open`, and a value of one
//! keeps a record where the document had more than the type says. The record
//! names every property the value has in the order it has them, the declared
//! ones with nothing against them and the others with their values, so it is
//! the value's order as well as its other properties. `plumb.rs` has the walk
//! and the reads; this is the half that writes.

use std::sync::Arc;
use super::*;

/// One thing a copy was made from, in the order the copy took them: what the
/// walk that names its properties replays.
pub(in crate::build) enum Came {
    /// A property written out by name.
    Key(String),
    /// A value of a layout, copied in.
    Layout { source: Operand, shape: u32 },
    /// What a value of no declared properties gave: its record, or
    /// `undefined` where it gave nothing.
    Record(Operand),
    /// The object behind a view an assertion made, copied in: the view, and
    /// the names the object has in the order it has them.
    View { source: Operand, view: u32, keys: Operand },
}

/// Whether a property name is an ECMAScript array index (`0 .. 2^32 - 2`),
/// which `Object.keys` orders numerically ahead of string keys.
fn is_array_index(name: &str) -> bool {
    let b = name.as_bytes();
    if b.is_empty() || b.len() > 10 || (b.len() > 1 && b[0] == b'0') {
        return false;
    }
    if !b.iter().all(u8::is_ascii_digit) {
        return false;
    }
    name.parse::<u64>().is_ok_and(|n| n < u64::from(u32::MAX))
}

impl<'a> Builder<'a> {
    /// Gives a copy the record of what its type does not declare, where
    /// anything it was made from had one or was a record itself.
    ///
    /// The fields are already the copy's, each from the last thing that had
    /// it. What is left is the order and the properties no field holds: the
    /// record is every name the copy has in the order it came by them, a
    /// name the copy's layout declares standing with nothing against it and
    /// any other with the value the last source gave it. A copy made only
    /// from values that keep no record makes none, and its list is its
    /// order as it was.
    pub(in crate::build) fn carry_rest(&mut self, made: &Operand, target: u32, came: &[Came]) -> R<()> {
        if crate::infer::shape_rest_slot(self.a, target).is_none() {
            return Ok(());
        }
        if !self.brings_rest(came) {
            return Ok(());
        }
        let held = crate::infer::rest_ty();
        let record_ty = held.inner().clone();
        let table = self.layout_names(target);
        let declared: Vec<String> = self.a.shapes[target as usize].fields.iter().map(|f| f.name.clone()).collect();
        let has_dynamic = came.iter().any(|c| matches!(c, Came::Record(_) | Came::View { .. }));
        let log_info = crate::infer::shape_log(self.a, target);
        // When spreading dynamic sources (`Came::Record` / `Came::View`) into
        // an open layout, try recording the exact JS property order in `made`'s
        // inline byte log without allocating a `rest` `TsMap`. Bail out to
        // `build` as soon as any layout brings a `rest` map or any dynamic key
        // is undeclared; if none are undeclared and no declared field is an
        // array index, the inline log is exact and `rest` stays `undefined`.
        let can_log = has_dynamic
            && declared.len() <= 255
            && !declared.iter().any(|n| is_array_index(n))
            && made.local().is_some()
            && log_info.is_some();

        let (build, done) = (self.fresh(), self.fresh());
        if can_log {
            for c in came {
                if let Came::Layout { source, shape } = c
                    && self.may_hold_rest(*shape)
                {
                    let rest_val = self.rest_of(source, *shape)?;
                    let has = self.into_temp(
                        RValue::Binary(BinOp::Ne, rest_val, Operand::Const(Const::Undef)),
                        Ty::Bool,
                        Repr::Int,
                    );
                    let cont = self.fresh();
                    self.terminate(Term::If { cond: has, then: build, else_: cont });
                    self.start(cont);
                }
            }
            let (log_slot, log_words) = log_info.expect("checked `log_info.is_some()`");
            let log = if declared.is_empty() {
                Vec::new()
            } else {
                self.log_registers(log_words)
            };
            let seen: Vec<LocalId> = if declared.is_empty() {
                Vec::new()
            } else {
                std::iter::repeat_with(|| {
                    let w = self.temp(Ty::Num, Repr::Int);
                    self.emit(StmtKind::Assign(Place::Local(w), RValue::Use(Operand::Const(Const::Int(0)))));
                    w
                })
                .take(declared.len().div_ceil(32))
                .collect()
            };
            for c in came {
                match c {
                    Came::Key(name) => {
                        if let Some(at) = declared.iter().position(|n| n == name) {
                            self.log_mark_const(&log, &seen, at);
                        }
                    }
                    Came::Layout { source, shape } => {
                        if declared.is_empty() {
                            continue;
                        }
                        self.each_widened(source, *shape, |b, at, layout| {
                            let Some(base) = at.local() else { return Ok(()) };
                            let owner = FieldOwner::Shape(layout);
                            let from = b.a.shapes[layout as usize].clone();
                            if from.fields.is_empty() {
                                return Ok(());
                            }
                            if from.ordered {
                                // Every `Came::Layout` was checked above to have
                                // `rest == undefined`, so an `ordered` (including
                                // `open`) layout's inline log holds its exact order.
                                return b.each_logged_key(base, layout, |b, i| {
                                    let name = &from.fields[i as usize].name;
                                    if let Some(target_at) = declared.iter().position(|n| n == name) {
                                        b.log_mark_const(&log, &seen, target_at);
                                    }
                                    Ok(())
                                });
                            }
                            b.each_key_order(base, layout, |b, entry| {
                                let Entry::Declared(names, whole) = entry else { return Ok(()) };
                                for name in names {
                                    let Some((i, _)) = from.field(name) else { continue };
                                    let Some(target_at) = declared.iter().position(|n| n == name) else { continue };
                                    let join = whole.then(|| b.is_present(base, &owner, i as u32)).flatten().map(|cond| {
                                        let (there, join) = (b.fresh(), b.fresh());
                                        b.terminate(Term::If { cond, then: there, else_: join });
                                        b.start(there);
                                        join
                                    });
                                    b.log_mark_const(&log, &seen, target_at);
                                    if let Some(join) = join {
                                        b.terminate(Term::Goto(join));
                                        b.start(join);
                                    }
                                }
                                Ok(())
                            })
                        })?;
                    }
                    Came::Record(record) => {
                        let has = self.into_temp(
                            RValue::Binary(BinOp::Ne, record.clone(), Operand::Const(Const::Undef)),
                            Ty::Bool,
                            Repr::Int,
                        );
                        let (walk, next) = (self.fresh(), self.fresh());
                        self.terminate(Term::If { cond: has, then: walk, else_: next });
                        self.start(walk);
                        let (given_rv, _, _) =
                            self.convert(RValue::Use(record.clone()), held.clone(), Repr::F64, &record_ty, Repr::F64);
                        let given = match record.local() {
                            Some(from) => self.borrow_temp(given_rv, record_ty.clone(), Repr::F64, from),
                            None => self.into_temp(given_rv, record_ty.clone(), Repr::F64),
                        };
                        let owner_op = if record.local().is_some() { record } else { &given };
                        let owner_local = owner_op.local().expect("`borrow_temp`/`into_temp` answers a local");
                        let pos = self.temp(Ty::Num, Repr::Int);
                        self.emit(StmtKind::Assign(Place::Local(pos), RValue::Use(Operand::Const(Const::Int(0)))));
                        let (head, turn) = (self.fresh(), self.fresh());
                        self.terminate(Term::Goto(head));
                        self.start(head);
                        let at = self.rt_call(
                            "ts_map_walk_next",
                            vec![given.clone(), Operand::Copy(Place::Local(pos))],
                            Ty::Num,
                            Repr::Int,
                        );
                        let at = self.into_temp(at, Ty::Num, Repr::Int);
                        let more = self.into_temp(
                            RValue::Binary(BinOp::Ge, at.clone(), Operand::Const(Const::Int(0))),
                            Ty::Bool,
                            Repr::Int,
                        );
                        self.terminate(Term::If { cond: more, then: turn, else_: next });
                        self.start(turn);
                        let step = self.into_temp(
                            RValue::Binary(BinOp::Add, at.clone(), Operand::Const(Const::Int(1))),
                            Ty::Num,
                            Repr::Int,
                        );
                        self.emit(StmtKind::Assign(Place::Local(pos), RValue::Use(step)));
                        let slot = self.slot_temp(Ty::Str, Repr::F64, owner_op);
                        let ks = self.rt_call("ts_map_walk_ks", vec![given.clone(), at], Ty::Num, Repr::Int);
                        self.emit(StmtKind::Assign(Place::Local(slot), ks));
                        let key = self.borrow_temp(RValue::Load(Place::Cell(slot)), Ty::Str, Repr::F64, owner_local);
                        let found = self.rt_call("ts_json_name_index", vec![table.clone(), key], Ty::Num, Repr::Int);
                        let found = self.into_temp(found, Ty::Num, Repr::Int);
                        let named = self.into_temp(
                            RValue::Binary(BinOp::Ge, found.clone(), Operand::Const(Const::Int(0))),
                            Ty::Bool,
                            Repr::Int,
                        );
                        let cont = self.fresh();
                        self.terminate(Term::If { cond: named, then: cont, else_: build });
                        self.start(cont);
                        if !declared.is_empty() {
                            self.log_mark_dynamic(&log, &seen, found);
                        }
                        self.terminate(Term::Goto(head));
                        self.start(next);
                    }
                    Came::View { keys, .. } => {
                        let Some(base) = keys.local() else { continue };
                        self.each_index(keys, |b, index| {
                            let key = b.borrow_temp(
                                RValue::Load(Place::Index { base, index: Box::new(index) }),
                                Ty::Str,
                                Repr::F64,
                                base,
                            );
                            let found = b.rt_call("ts_json_name_index", vec![table.clone(), key], Ty::Num, Repr::Int);
                            let found = b.into_temp(found, Ty::Num, Repr::Int);
                            let named = b.into_temp(
                                RValue::Binary(BinOp::Ge, found.clone(), Operand::Const(Const::Int(0))),
                                Ty::Bool,
                                Repr::Int,
                            );
                            let cont = b.fresh();
                            b.terminate(Term::If { cond: named, then: cont, else_: build });
                            b.start(cont);
                            if !declared.is_empty() {
                                b.log_mark_dynamic(&log, &seen, found);
                            }
                            Ok(())
                        })?;
                    }
                }
            }
            if !declared.is_empty() {
                let made_base = made.local().expect("checked `made.local().is_some()`");
                for w in 0..log_words {
                    self.emit(StmtKind::Assign(
                        Place::Field { base: made_base, index: log_slot + w, owner: FieldOwner::Shape(target) },
                        RValue::Use(Operand::Copy(Place::Local(log[w as usize]))),
                    ));
                }
            }
            self.terminate(Term::Goto(done));
        } else {
            let need = self.temp(Ty::Bool, Repr::Int);
            self.emit(StmtKind::Assign(Place::Local(need), RValue::Use(Operand::Const(Const::Bool(false)))));
            for c in came {
                let held = match c {
                    Came::Layout { source, shape } if self.may_hold_rest(*shape) => self.rest_of(source, *shape)?,
                    Came::Record(record) => record.clone(),
                    // The order a view's object has its properties in is that
                    // object's, which no list written here can be told.
                    Came::View { .. } => {
                        self.emit(StmtKind::Assign(Place::Local(need), RValue::Use(Operand::Const(Const::Bool(true)))));
                        continue;
                    }
                    _ => continue,
                };
                let has = self.into_temp(RValue::Binary(BinOp::Ne, held, Operand::Const(Const::Undef)), Ty::Bool, Repr::Int);
                let any = self.into_temp(RValue::Binary(BinOp::BitOr, Operand::Copy(Place::Local(need)), has), Ty::Bool, Repr::Int);
                self.emit(StmtKind::Assign(Place::Local(need), RValue::Use(any)));
            }
            self.terminate(Term::If { cond: Operand::Copy(Place::Local(need)), then: build, else_: done });
        }
        self.start(build);
        let rest = self.dict_new(&Ty::Unknown, record_ty.clone());
        let rest = self.into_temp(rest, record_ty.clone(), Repr::F64);
        for c in came {
            match c {
                Came::Key(name) => {
                    if declared.contains(name) {
                        let key = Operand::Const(Const::Str(self.intern(name)));
                        self.rest_mark(&rest, key);
                    }
                }
                Came::Layout { source, shape } => {
                    self.each_widened(source, *shape, |b, at, layout| {
                        let Some(base) = at.local() else { return Ok(()) };
                        let owner = FieldOwner::Shape(layout);
                        let from = b.a.shapes[layout as usize].clone();
                        b.each_key_order(base, layout, |b, entry| {
                            let (names, whole) = match entry {
                                Entry::Declared(names, whole) => (names, whole),
                                Entry::Other { key, value } => {
                                    b.rest_take(&rest, &table, key, value);
                                    return Ok(());
                                }
                            };
                            for name in names {
                                let Some((i, _)) = from.field(name) else { continue };
                                if !declared.contains(name) {
                                    continue;
                                }
                                // A walk in the layout's own order visits
                                // every property it declares, and the copy
                                // has only the ones the value had.
                                let join = whole.then(|| b.is_present(base, &owner, i as u32)).flatten().map(|cond| {
                                    let (there, join) = (b.fresh(), b.fresh());
                                    b.terminate(Term::If { cond, then: there, else_: join });
                                    b.start(there);
                                    join
                                });
                                let key = Operand::Const(Const::Str(b.intern(name)));
                                b.rest_mark(&rest, key);
                                if let Some(join) = join {
                                    b.terminate(Term::Goto(join));
                                    b.start(join);
                                }
                            }
                            Ok(())
                        })
                    })?;
                }
                Came::Record(record) => {
                    let has = self.into_temp(RValue::Binary(BinOp::Ne, record.clone(), Operand::Const(Const::Undef)), Ty::Bool, Repr::Int);
                    let (walk, next) = (self.fresh(), self.fresh());
                    self.terminate(Term::If { cond: has, then: walk, else_: next });
                    self.start(walk);
                    let (given, _, _) = self.convert(RValue::Use(record.clone()), held.clone(), Repr::F64, &record_ty, Repr::F64);
                    let given = self.into_temp(given, record_ty.clone(), Repr::F64);
                    let listed = Ty::Array(Arc::new(Ty::Str));
                    let keys = self.rt_call("ts_record_keys", vec![given.clone()], listed.clone(), Repr::F64);
                    let keys = self.into_temp(keys, listed, Repr::F64);
                    let base = keys.local().expect("`into_temp` answers a local");
                    self.each_index(&keys, |b, index| {
                        let key = b.into_temp(RValue::Load(Place::Index { base, index: Box::new(index) }), Ty::Str, Repr::F64);
                        let value = b.record_value(given.clone(), key.clone());
                        let value = b.into_temp(value, Ty::Unknown, Repr::F64);
                        b.rest_take(&rest, &table, key, value);
                        Ok(())
                    })?;
                    self.terminate(Term::Goto(next));
                    self.start(next);
                }
                Came::View { source, view, keys } => {
                    let Some(base) = keys.local() else { continue };
                    self.each_index(keys, |b, index| {
                        let key = b.into_temp(RValue::Load(Place::Index { base, index: Box::new(index) }), Ty::Str, Repr::F64);
                        let found = b.rt_call("ts_json_name_index", vec![table.clone(), key.clone()], Ty::Num, Repr::Int);
                        let found = b.into_temp(found, Ty::Num, Repr::Int);
                        let named = b.into_temp(RValue::Binary(BinOp::Ge, found, Operand::Const(Const::Int(0))), Ty::Bool, Repr::Int);
                        let (mark, hold, next) = (b.fresh(), b.fresh(), b.fresh());
                        b.terminate(Term::If { cond: named, then: mark, else_: hold });
                        b.start(mark);
                        b.rest_mark(&rest, key.clone());
                        b.terminate(Term::Goto(next));
                        b.start(hold);
                        let value = b.view_index_get(source.clone(), *view, key.clone());
                        let value = b.into_temp(value, Ty::Unknown, Repr::F64);
                        b.dict_set(rest.clone(), key, value);
                        b.terminate(Term::Goto(next));
                        b.start(next);
                        Ok(())
                    })?;
                }
            }
        }
        let (rv, ty, repr) = self.convert(RValue::Use(rest), record_ty, Repr::F64, &held, Repr::F64);
        let rest = self.materialise(rv, ty, repr);
        self.set_rest(made, target, rest);
        self.terminate(Term::Goto(done));
        self.start(done);
        Ok(())
    }

    /// Append a compile-time-known declared field index to an in-register order
    /// log if it has not been seen yet.
    fn log_mark_const(&mut self, log: &[LocalId], seen: &[LocalId], at: usize) {
        let word = seen[at / 32];
        let bit = Operand::Const(Const::Int(1i64 << (at % 32)));
        let had = self.into_temp(
            RValue::Binary(BinOp::BitAnd, Operand::Copy(Place::Local(word)), bit.clone()),
            Ty::Num,
            Repr::Int,
        );
        let fresh = self.into_temp(
            RValue::Binary(BinOp::Eq, had, Operand::Const(Const::Int(0))),
            Ty::Bool,
            Repr::Int,
        );
        let (add, next) = (self.fresh(), self.fresh());
        self.terminate(Term::If { cond: fresh, then: add, else_: next });
        self.start(add);
        let with = self.into_temp(
            RValue::Binary(BinOp::BitOr, Operand::Copy(Place::Local(word)), bit),
            Ty::Num,
            Repr::Int,
        );
        self.emit(StmtKind::Assign(Place::Local(word), RValue::Use(with)));
        self.log_append(log, Operand::Const(Const::Int(at as i64 + 1)));
        self.terminate(Term::Goto(next));
        self.start(next);
    }

    /// Append a dynamically resolved declared field index (`0..declared.len()`)
    /// to an in-register order log if it has not been seen yet.
    fn log_mark_dynamic(&mut self, log: &[LocalId], seen: &[LocalId], index: Operand) {
        let valid = self.into_temp(
            RValue::Binary(BinOp::Ge, index.clone(), Operand::Const(Const::Int(0))),
            Ty::Bool,
            Repr::Int,
        );
        let (ok, done) = (self.fresh(), self.fresh());
        self.terminate(Term::If { cond: valid, then: ok, else_: done });
        self.start(ok);
        let within = if seen.len() == 1 {
            index.clone()
        } else {
            self.into_temp(
                RValue::Binary(BinOp::BitAnd, index.clone(), Operand::Const(Const::Int(31))),
                Ty::Num,
                Repr::Int,
            )
        };
        let bit = self.into_temp(
            RValue::Binary(BinOp::Shl, Operand::Const(Const::Int(1)), within),
            Ty::Num,
            Repr::Int,
        );
        let entry = self.into_temp(
            RValue::Binary(BinOp::Add, index.clone(), Operand::Const(Const::Int(1))),
            Ty::Num,
            Repr::Int,
        );
        let mark_in = |b: &mut Self, word: LocalId| {
            let had = b.into_temp(
                RValue::Binary(BinOp::BitAnd, Operand::Copy(Place::Local(word)), bit.clone()),
                Ty::Num,
                Repr::Int,
            );
            let fresh = b.into_temp(
                RValue::Binary(BinOp::Eq, had, Operand::Const(Const::Int(0))),
                Ty::Bool,
                Repr::Int,
            );
            let (add, next) = (b.fresh(), b.fresh());
            b.terminate(Term::If { cond: fresh, then: add, else_: next });
            b.start(add);
            let with = b.into_temp(
                RValue::Binary(BinOp::BitOr, Operand::Copy(Place::Local(word)), bit.clone()),
                Ty::Num,
                Repr::Int,
            );
            b.emit(StmtKind::Assign(Place::Local(word), RValue::Use(with)));
            b.log_append(log, entry.clone());
            b.terminate(Term::Goto(next));
            b.start(next);
        };
        if let [only] = seen {
            mark_in(self, *only);
            self.terminate(Term::Goto(done));
        } else {
            let which = self.into_temp(
                RValue::Binary(BinOp::Shr, index, Operand::Const(Const::Int(5))),
                Ty::Num,
                Repr::Int,
            );
            let arms: Vec<(Const, BlockId)> = (0..seen.len()).map(|w| (Const::Int(w as i64), self.fresh())).collect();
            self.terminate(Term::Switch { scrutinee: which, arms: arms.clone(), default: done });
            for (w, (_, block)) in arms.iter().enumerate() {
                self.start(*block);
                mark_in(self, seen[w]);
                self.terminate(Term::Goto(done));
            }
        }
        self.start(done);
    }

    /// Refuses a walk that is written from a layout's declared names where a
    /// value of the layout may hold more: node's walk has those too, and
    /// leaving them out is a different answer nobody would be told about.
    pub(in crate::build) fn declared_only(&self, what: &str, shape: u32, span: Span) -> R<()> {
        if !self.may_hold_rest(shape) {
            return Ok(());
        }
        err(
            self.file,
            span,
            format!(
                "{what} is written from the properties `{}` declares, and a value of it read out of a \
                 document may hold others, which node's has too; write the ones this needs into an \
                 object of its own",
                self.a.show(&Ty::Shape(shape))
            ),
        )
    }

    /// Whether any of what a copy was made from may have brought a property
    /// its own type does not declare.
    pub(in crate::build) fn brings_rest(&self, came: &[Came]) -> bool {
        came.iter().any(|c| match c {
            Came::Layout { shape, .. } => self.may_hold_rest(*shape),
            Came::Record(_) | Came::View { .. } => true,
            Came::Key(_) => false,
        })
    }

    /// `...view` into a layout, where the view is one an assertion made:
    /// each property the layout declares asked of the object behind the
    /// view, read through the view where the object has it and left as it
    /// was where it has not. A property the layout requires that the object
    /// lacks and nothing later writes stops there, the slot having no value
    /// of its type to hold.
    pub(in crate::build) fn spread_view(
        &mut self,
        source: &Operand,
        view: u32,
        shape: &crate::infer::Shape,
        later: &[bool],
        values: &mut [Option<Operand>],
        spread: &mut Vec<(Operand, Vec<(u32, u32)>)>,
        span: Span,
    ) -> R<Came> {
        let viewed = Ty::Iface(view);
        let members = self.a.shapes[view as usize].fields.clone();
        for (at, want) in shape.fields.iter().enumerate() {
            let Some(member) = members.iter().find(|m| m.name == want.name) else { continue };
            let key = Operand::Const(Const::Str(self.intern(&want.name)));
            let has = self.view_index_has(source.clone(), view, key, false);
            let has = self.into_temp(has, Ty::Bool, Repr::Int);
            let out = self.temp(want.ty.clone(), want.repr);
            let before = values[at].clone();
            let required = before.is_none() && !want.may_be_absent() && !later.get(at).copied().unwrap_or(false);
            let keep = before.unwrap_or_else(|| zero_of(&want.ty, want.repr));
            self.emit(StmtKind::Assign(Place::Local(out), RValue::Use(keep)));
            let (take, gone, next) = (self.fresh(), self.fresh(), self.fresh());
            self.terminate(Term::If { cond: has.clone(), then: take, else_: gone });
            self.start(take);
            let (rv, t, r) = self.member_value(source.clone(), &viewed, &want.name, &member.ty)?;
            let (rv, _, _) = self.convert(rv, t, r, &want.ty, want.repr);
            self.emit(StmtKind::Assign(Place::Local(out), rv));
            self.terminate(Term::Goto(next));
            self.start(gone);
            if required {
                self.stop_asserting();
            } else {
                self.terminate(Term::Goto(next));
            }
            self.start(next);
            values[at] = Some(Operand::Copy(Place::Local(out)));
            if want.may_be_absent() {
                spread.push((has, vec![(0, at as u32)]));
            }
        }
        // A value of a kind whose own properties nothing here lists, a
        // `Buffer` or a `Map` where a layout was asserted, is one arm of the
        // many an `unknown` may be. The program stops there by name if it is
        // ever that, rather than the build stopping for an arm no run takes.
        // Only an `open` target passes the returned `Came::View` to
        // `carry_rest`; a closed target discards `keys`, so skip allocating it.
        let keys = if shape.open {
            match self.own_keys(source, &viewed, span) {
                Ok(keys) => keys,
                Err(_) => {
                    let refuse = self.rt_call("ts_unknown_opaque", vec![], Ty::Void, Repr::Int);
                    self.emit(StmtKind::Eval(refuse));
                    zero_of(&Ty::Array(Arc::new(Ty::Str)), Repr::F64)
                }
            }
        } else {
            zero_of(&Ty::Array(Arc::new(Ty::Str)), Repr::F64)
        };
        Ok(Came::View { source: source.clone(), view, keys })
    }

    /// A name the copy's layout declares, put in the record where the copy
    /// first has it.
    pub(in crate::build) fn rest_mark(&mut self, rest: &Operand, key: Operand) {
        let mark = self.rt_call("ts_rest_mark", vec![rest.clone(), key], Ty::Void, Repr::Int);
        self.emit(StmtKind::Eval(mark));
    }

    /// One property a source had past its own type: a name the copy's
    /// layout declares is in a field already and only takes its place, and
    /// any other is the record's to hold.
    fn rest_take(&mut self, rest: &Operand, table: &Operand, key: Operand, value: Operand) {
        let found = self.rt_call("ts_json_name_index", vec![table.clone(), key.clone()], Ty::Num, Repr::Int);
        let found = self.into_temp(found, Ty::Num, Repr::Int);
        let named = self.into_temp(RValue::Binary(BinOp::Ge, found, Operand::Const(Const::Int(0))), Ty::Bool, Repr::Int);
        let (mark, hold, next) = (self.fresh(), self.fresh(), self.fresh());
        self.terminate(Term::If { cond: named, then: mark, else_: hold });
        self.start(mark);
        self.rest_mark(rest, key.clone());
        self.terminate(Term::Goto(next));
        self.start(hold);
        self.dict_set(rest.clone(), key, value);
        self.terminate(Term::Goto(next));
        self.start(next);
    }

    /// Every entry of a record written into another whose values are held
    /// differently, each converted on the way: a string is not the word an
    /// `unknown` holding one is.
    pub(in crate::build) fn record_into(&mut self, target: &Operand, value_ty: &Ty, source: &Operand, held: &Ty) -> R<()> {
        let listed = Ty::Array(Arc::new(Ty::Str));
        let keys = self.rt_call("ts_record_keys", vec![source.clone()], listed.clone(), Repr::F64);
        let keys = self.into_temp(keys, listed, Repr::F64);
        let base = keys.local().expect("`into_temp` answers a local");
        self.each_index(&keys, |b, index| {
            let key = b.into_temp(RValue::Load(Place::Index { base, index: Box::new(index) }), Ty::Str, Repr::F64);
            let read = held.clone().opt();
            let value = b.dict_get(source.clone(), key.clone(), held, read.clone(), Repr::F64);
            let (rv, t, r) = b.convert(value, read, Repr::F64, value_ty, Repr::F64);
            let value = b.materialise(rv, t, r);
            b.dict_set(target.clone(), key, value);
            Ok(())
        })
    }

    /// What a value of no declared properties has to spread, as a record of
    /// `unknown`s in `out`, which is left as it was where the value spreads
    /// nothing: a record as itself, and an object of a layout the program
    /// boxes as the record of everything that object has. `null`,
    /// `undefined`, a number and a boolean spread nothing, as JavaScript
    /// has it, and any other value stops the program in `ts_spread_source`.
    pub(in crate::build) fn spread_record(&mut self, value: &Operand, out: LocalId) {
        let record = Ty::Dict(Arc::new(Ty::Unknown));
        let held = crate::infer::rest_ty();
        let join = self.fresh();
        if self.a.described.iter().any(|t| matches!(t, Ty::Shape(_) | Ty::Class(_))) {
            let fields = self.boxed_fields(value);
            let given = self.into_temp(RValue::Binary(BinOp::Ne, fields.clone(), Operand::Const(Const::Undef)), Ty::Bool, Repr::Int);
            let (found, next) = (self.fresh(), self.fresh());
            self.terminate(Term::If { cond: given, then: found, else_: next });
            self.start(found);
            self.emit(StmtKind::Assign(Place::Local(out), RValue::Use(fields)));
            self.terminate(Term::Goto(join));
            self.start(next);
        }
        let gives = self.rt_call("ts_spread_source", vec![value.clone(), Operand::Const(Const::Undef)], Ty::Bool, Repr::Int);
        let gives = self.materialise(gives, Ty::Bool, Repr::Int);
        let there = self.fresh();
        self.terminate(Term::If { cond: gives, then: there, else_: join });
        self.start(there);
        let given = self.sum_get(&Ty::Unknown, &record, value.clone());
        let given = self.into_temp(given, record.clone(), Repr::F64);
        let (rv, _, _) = self.convert(RValue::Use(given), record, Repr::F64, &held, Repr::F64);
        self.emit(StmtKind::Assign(Place::Local(out), rv));
        self.terminate(Term::Goto(join));
        self.start(join);
    }

    /// What a spread of a layout's value brings to a property the copy's
    /// layout declares and the source's does not: the value the source holds
    /// under that name past its own type, read as the property's type the
    /// way an assertion reads an `unknown`, and whatever was there before
    /// where the source has none. The word answers whether it had one.
    pub(in crate::build) fn spread_undeclared(
        &mut self,
        source: &Operand,
        shape: u32,
        want: &crate::infer::Field,
        prev: Option<Operand>,
    ) -> R<(Operand, Operand)> {
        let key = Operand::Const(Const::Str(self.intern(&want.name)));
        let has = self.rest_entry(source, shape, key.clone())?;
        let out = self.temp(want.ty.clone(), want.repr);
        let (there, gone, join) = (self.fresh(), self.fresh(), self.fresh());
        self.terminate(Term::If { cond: has.clone(), then: there, else_: gone });
        self.start(there);
        let value = self.rest_value(source, shape, key)?;
        let held = self.narrowed_slot(RValue::Use(value), &want.ty, want.repr)?;
        self.emit(StmtKind::Assign(Place::Local(out), RValue::Use(held)));
        self.terminate(Term::Goto(join));
        self.start(gone);
        let keep = prev.unwrap_or_else(|| zero_of(&want.ty, want.repr));
        self.emit(StmtKind::Assign(Place::Local(out), RValue::Use(keep)));
        self.terminate(Term::Goto(join));
        self.start(join);
        Ok((Operand::Copy(Place::Local(out)), has))
    }

    /// The function that answers a value's record, making it where the value
    /// had none: a record of the properties it has so far, in the order its
    /// list gives them, which is what the record is from then on.
    fn rest_opener(&mut self, shape: u32) -> R<String> {
        if let Some(name) = self.rest_openers.get(&shape) {
            return Ok(name.clone());
        }
        let name = format!("ts.layout.rest.{}", self.rest_openers.len());
        self.rest_openers.insert(shape, name.clone());
        let held = crate::infer::rest_ty();
        let record = held.inner().clone();
        let saved = self.swap_out();
        self.body = Body::new(name.clone(), (record.clone(), Repr::F64));
        let object = self.body.new_local(Ty::Shape(shape), Repr::F64, None);
        self.body.params.push(object);
        let entry = self.fresh();
        self.start_entry(entry);
        let built = (|| -> R<()> {
            let Some(slot) = crate::infer::shape_rest_slot(self.a, shape) else {
                return err(self.file, self.span, "this layout keeps no record of what its type does not declare");
            };
            let place = Place::Field { base: object, index: slot, owner: FieldOwner::Shape(shape) };
            let rest = self.into_temp(RValue::Load(place.clone()), held.clone(), Repr::F64);
            let has = self.into_temp(RValue::Binary(BinOp::Ne, rest.clone(), Operand::Const(Const::Undef)), Ty::Bool, Repr::Int);
            let (have, make) = (self.fresh(), self.fresh());
            self.terminate(Term::If { cond: has, then: have, else_: make });
            self.start(have);
            let (rv, ty, repr) = self.convert(RValue::Use(rest), held.clone(), Repr::F64, &record, Repr::F64);
            let kept = self.materialise(rv, ty, repr);
            self.terminate(Term::Return(Some(kept)));
            self.start(make);
            let made = self.dict_new(&Ty::Unknown, record.clone());
            let made = self.into_temp(made, record.clone(), Repr::F64);
            let names: Vec<String> = self.a.shapes[shape as usize].fields.iter().map(|f| f.name.clone()).collect();
            self.each_logged_key(object, shape, |b, i| {
                let key = Operand::Const(Const::Str(b.intern(&names[i as usize])));
                b.dict_set(made.clone(), key, Operand::Const(Const::Undef));
                Ok(())
            })?;
            let (rv, _, _) = self.convert(RValue::Use(made.clone()), record.clone(), Repr::F64, &held, Repr::F64);
            self.emit(StmtKind::Assign(place, rv));
            self.terminate(Term::Return(Some(made)));
            Ok(())
        })();
        let body = std::mem::replace(&mut self.body, Body::new(String::new(), (Ty::Void, Repr::Int)));
        self.swap_in(saved);
        built?;
        self.extra.push(body);
        Ok(name)
    }

    /// A value's record of what its type does not declare, there from here
    /// on whether or not it was before.
    pub(in crate::build) fn open_rest(&mut self, object: &Operand, shape: u32) -> R<Operand> {
        let opener = self.rest_opener(shape)?;
        let record = crate::infer::rest_ty().inner().clone();
        let call = self.user_call(opener, vec![object.clone()], record.clone(), Repr::F64);
        Ok(self.into_temp(call, record, Repr::F64))
    }

    /// The function that stores a property of a layout's value under a name
    /// the run supplies: into the field the name is, read as that field's
    /// type the way an assertion reads an `unknown`, and into the value's
    /// record where the layout declares no such name.
    pub(in crate::build) fn layout_setter(&mut self, shape: u32) -> R<String> {
        if let Some(name) = self.layout_setters.get(&shape) {
            return Ok(name.clone());
        }
        let name = format!("ts.layout.set.{}", self.layout_setters.len());
        self.layout_setters.insert(shape, name.clone());
        let saved = self.swap_out();
        self.body = Body::new(name.clone(), (Ty::Void, Repr::Int));
        self.body.small = true;
        let object = self.body.new_local(Ty::Shape(shape), Repr::F64, None);
        let key = self.body.new_local(Ty::Str, Repr::F64, None);
        let value = self.body.new_local(Ty::Unknown, Repr::F64, None);
        self.body.params.extend([object, key, value]);
        let entry = self.fresh();
        self.start_entry(entry);
        let built = (|| -> R<()> {
            let (key, value) = (Operand::Copy(Place::Local(key)), Operand::Copy(Place::Local(value)));
            let owner = FieldOwner::Shape(shape);
            for (index, field) in self.a.shapes[shape as usize].fields.clone().into_iter().enumerate() {
                let name = Operand::Const(Const::Str(self.intern(&field.name)));
                let same = self.rt_call("ts_str_eq", vec![key.clone(), name], Ty::Bool, Repr::Int);
                let same = self.into_temp(same, Ty::Bool, Repr::Int);
                let (found, next) = (self.fresh(), self.fresh());
                self.terminate(Term::If { cond: same, then: found, else_: next });
                self.start(found);
                match self.narrowed_slot(RValue::Use(value.clone()), &field.ty, field.repr) {
                    Ok(held) => {
                        self.emit(StmtKind::Assign(
                            Place::Field { base: object, index: index as u32, owner: owner.clone() },
                            RValue::Use(held),
                        ));
                        self.terminate(Term::Return(None));
                    }
                    // A field no `unknown` is read as holds nothing a
                    // document could have put there.
                    Err(_) => {
                        let refuse = self.rt_call("ts_unknown_cast", vec![], Ty::Void, Repr::Int);
                        self.emit(StmtKind::Eval(refuse));
                        self.terminate(Term::Unreachable);
                    }
                }
                self.start(next);
            }
            let rest = self.open_rest(&Operand::Copy(Place::Local(object)), shape)?;
            self.dict_set(rest, key, value);
            self.terminate(Term::Return(None));
            Ok(())
        })();
        let body = std::mem::replace(&mut self.body, Body::new(String::new(), (Ty::Void, Repr::Int)));
        self.swap_in(saved);
        built?;
        self.extra.push(body);
        Ok(name)
    }

    /// `o[k] = v` where `k` is whatever the run has and `v` an `unknown`,
    /// for an object whose layout keeps what its type does not declare.
    pub(in crate::build) fn store_named(
        &mut self,
        target: &Operand,
        owner: &FieldOwner,
        key: Operand,
        value: Operand,
        span: Span,
    ) -> R<()> {
        if let FieldOwner::Class(class) = owner
            && crate::infer::class_rest_slot(self.a, class).is_some()
        {
            let setter = self.class_setter(class)?;
            let call = self.user_call(setter, vec![target.clone(), key, value], Ty::Void, Repr::Int);
            self.emit(StmtKind::Eval(call));
            return Ok(());
        }
        let shape = match owner {
            FieldOwner::Shape(shape) if crate::infer::shape_rest_slot(self.a, *shape).is_some() => *shape,
            _ => {
                let held = match owner {
                    FieldOwner::Shape(shape) => self.a.show(&Ty::Shape(*shape)).to_string(),
                    FieldOwner::Class(class) => class.clone(),
                    _ => "this object".to_string(),
                };
                return err(
                    self.file,
                    span,
                    format!(
                        "a value read out of a document may bring a property its type does not declare, \
                         and `{held}` has nowhere to keep one"
                    ),
                );
            }
        };
        let setter = self.layout_setter(shape)?;
        let call = self.user_call(setter, vec![target.clone(), key, value], Ty::Void, Repr::Int);
        self.emit(StmtKind::Eval(call));
        Ok(())
    }

    /// Load the optional overflow record (`Dict<Unknown> | undefined`) from an
    /// `open` class instance.
    pub(in crate::build) fn class_rest_of(&mut self, object: &Operand, class: &str) -> R<Operand> {
        let Some(slot) = crate::infer::class_rest_slot(self.a, class) else {
            return Ok(Operand::Const(Const::Undef));
        };
        let Some(base) = object.local() else {
            return err(self.file, self.span, "reading dynamic class properties needs an object local");
        };
        let place = Place::Field { base, index: slot, owner: FieldOwner::Class(class.to_string()) };
        Ok(self.into_temp(RValue::Load(place), crate::infer::rest_ty(), Repr::F64))
    }

    /// Lazily allocate and return the overflow record of an `open` class instance.
    fn class_rest_opener(&mut self, class: &str) -> R<String> {
        if let Some(name) = self.class_rest_openers.get(class) {
            return Ok(name.clone());
        }
        let name = format!("ts.class.rest.{}", self.class_rest_openers.len());
        self.class_rest_openers.insert(class.to_string(), name.clone());
        let held = crate::infer::rest_ty();
        let record = held.inner().clone();
        let saved = self.swap_out();
        self.body = Body::new(name.clone(), (record.clone(), Repr::F64));
        let object = self.body.new_local(Ty::Class(class.to_string()), Repr::F64, None);
        self.body.params.push(object);
        let entry = self.fresh();
        self.start_entry(entry);
        let built = (|| -> R<()> {
            let Some(slot) = crate::infer::class_rest_slot(self.a, class) else {
                return err(self.file, self.span, "this class has no overflow property record");
            };
            let place = Place::Field { base: object, index: slot, owner: FieldOwner::Class(class.to_string()) };
            let rest = self.into_temp(RValue::Load(place.clone()), held.clone(), Repr::F64);
            let has = self.into_temp(RValue::Binary(BinOp::Ne, rest.clone(), Operand::Const(Const::Undef)), Ty::Bool, Repr::Int);
            let (have, make) = (self.fresh(), self.fresh());
            self.terminate(Term::If { cond: has, then: have, else_: make });
            self.start(have);
            let (rv, ty, repr) = self.convert(RValue::Use(rest), held.clone(), Repr::F64, &record, Repr::F64);
            let kept = self.materialise(rv, ty, repr);
            self.terminate(Term::Return(Some(kept)));
            self.start(make);
            let made = self.dict_new(&Ty::Unknown, record.clone());
            let made = self.into_temp(made, record.clone(), Repr::F64);
            let (rv, _, _) = self.convert(RValue::Use(made.clone()), record.clone(), Repr::F64, &held, Repr::F64);
            self.emit(StmtKind::Assign(place, rv));
            self.terminate(Term::Return(Some(made)));
            Ok(())
        })();
        let body = std::mem::replace(&mut self.body, Body::new(String::new(), (Ty::Void, Repr::Int)));
        self.swap_in(saved);
        built?;
        self.extra.push(body);
        Ok(name)
    }

    pub(in crate::build) fn open_class_rest(&mut self, object: &Operand, class: &str) -> R<Operand> {
        let opener = self.class_rest_opener(class)?;
        let record = crate::infer::rest_ty().inner().clone();
        let call = self.user_call(opener, vec![object.clone()], record.clone(), Repr::F64);
        Ok(self.into_temp(call, record, Repr::F64))
    }

    /// Read a dynamic property from an `open` class's overflow record as `unknown`.
    pub(in crate::build) fn class_rest_get(&mut self, object: &Operand, class: &str, key: Operand) -> R<Operand> {
        let rest = self.class_rest_of(object, class)?;
        let has = self.into_temp(RValue::Binary(BinOp::Ne, rest.clone(), Operand::Const(Const::Undef)), Ty::Bool, Repr::Int);
        let out = self.temp(Ty::Unknown, Repr::F64);
        let (rv_u, _, _) = self.convert(RValue::Use(Operand::Const(Const::Undef)), Ty::Undef, Repr::F64, &Ty::Unknown, Repr::F64);
        self.emit(StmtKind::Assign(Place::Local(out), rv_u));
        let (hit, join) = (self.fresh(), self.fresh());
        self.terminate(Term::If { cond: has, then: hit, else_: join });
        self.start(hit);
        let record = crate::infer::rest_ty().inner().clone();
        let (rv, _, _) = self.convert(RValue::Use(rest), crate::infer::rest_ty(), Repr::F64, &record, Repr::F64);
        let dict = self.into_temp(rv, record, Repr::F64);
        self.rest_dict_read_into(dict, key, out, join);
        self.start(join);
        Ok(Operand::Copy(Place::Local(out)))
    }

    /// Check whether an `open` class's overflow record holds `key`.
    pub(in crate::build) fn class_rest_has(&mut self, object: &Operand, class: &str, key: Operand) -> R<Operand> {
        let rest = self.class_rest_of(object, class)?;
        let has = self.into_temp(RValue::Binary(BinOp::Ne, rest.clone(), Operand::Const(Const::Undef)), Ty::Bool, Repr::Int);
        let out = self.temp(Ty::Bool, Repr::Int);
        self.emit(StmtKind::Assign(Place::Local(out), RValue::Use(Operand::Const(Const::Bool(false)))));
        let (hit, join) = (self.fresh(), self.fresh());
        self.terminate(Term::If { cond: has, then: hit, else_: join });
        self.start(hit);
        let record = crate::infer::rest_ty().inner().clone();
        let (rv, _, _) = self.convert(RValue::Use(rest), crate::infer::rest_ty(), Repr::F64, &record, Repr::F64);
        let dict = self.into_temp(rv, record, Repr::F64);
        let found = self.rt_call("ts_map_has_str", vec![dict, key], Ty::Bool, Repr::Int);
        self.emit(StmtKind::Assign(Place::Local(out), found));
        self.terminate(Term::Goto(join));
        self.start(join);
        Ok(Operand::Copy(Place::Local(out)))
    }

    /// Read a dynamic property from a class's per-instance prototype (`@@instance_proto`) as `unknown`.
    pub(in crate::build) fn class_instance_proto_get(
        &mut self,
        object: &Operand,
        class: &str,
        key: Operand,
    ) -> R<Operand> {
        let Some(proto_idx) = self
            .a
            .classes
            .get(class)
            .and_then(|ci| ci.instance_proto.as_ref())
            .map(|(idx, _)| *idx)
        else {
            let (rv, _, _) = self.convert(
                RValue::Use(Operand::Const(Const::Undef)),
                Ty::Undef,
                Repr::F64,
                &Ty::Unknown,
                Repr::F64,
            );
            return Ok(self.materialise(rv, Ty::Unknown, Repr::F64));
        };
        let cty = Ty::Class(class.to_string());
        let obj_local = match object.local() {
            Some(l) => l,
            None => self
                .into_temp(RValue::Use(object.clone()), cty.clone(), Repr::F64)
                .local()
                .expect("materialised class"),
        };
        let proto = self.into_temp(
            RValue::Load(Place::Field {
                base: obj_local,
                index: proto_idx,
                owner: FieldOwner::Class(class.to_string()),
            }),
            Ty::Unknown,
            Repr::F64,
        );
        let self_unk = if self.can_widen_to_unknown(&cty) {
            let (srv, st, sr) = self.convert(
                RValue::Use(Operand::Copy(Place::Local(obj_local))),
                cty,
                Repr::F64,
                &Ty::Unknown,
                Repr::F64,
            );
            self.materialise(srv, st, sr)
        } else {
            Operand::Const(Const::Undef)
        };
        let getter = self.map_proto_getter();
        let rv = self.user_call(getter, vec![proto, key, self_unk], Ty::Unknown, Repr::F64);
        Ok(self.into_temp(rv, Ty::Unknown, Repr::F64))
    }

    /// Check whether a class's per-instance prototype (`@@instance_proto`) holds `key`.
    pub(in crate::build) fn class_instance_proto_has(
        &mut self,
        object: &Operand,
        class: &str,
        key: Operand,
    ) -> R<Operand> {
        let Some(proto_idx) = self
            .a
            .classes
            .get(class)
            .and_then(|ci| ci.instance_proto.as_ref())
            .map(|(idx, _)| *idx)
        else {
            return Ok(Operand::Const(Const::Bool(false)));
        };
        let cty = Ty::Class(class.to_string());
        let obj_local = match object.local() {
            Some(l) => l,
            None => self
                .into_temp(RValue::Use(object.clone()), cty, Repr::F64)
                .local()
                .expect("materialised class"),
        };
        let proto = self.into_temp(
            RValue::Load(Place::Field {
                base: obj_local,
                index: proto_idx,
                owner: FieldOwner::Class(class.to_string()),
            }),
            Ty::Unknown,
            Repr::F64,
        );
        let out = self.temp(Ty::Bool, Repr::Int);
        self.emit(StmtKind::Assign(Place::Local(out), RValue::Use(Operand::Const(Const::Bool(false)))));
        let is_nullish = self.is_nullish(proto.clone(), &Ty::Unknown);
        let (check_bb, join_bb) = (self.fresh(), self.fresh());
        self.terminate(Term::If { cond: is_nullish, then: join_bb, else_: check_bb });
        self.start(check_bb);
        let has_fn = self.property_has_getter(&Ty::Unknown, true)?;
        let raw = self.user_call(
            has_fn,
            vec![proto, key, Operand::Const(Const::Int(1))],
            Ty::Num,
            Repr::Int,
        );
        let raw = self.into_temp(raw, Ty::Num, Repr::Int);
        let found = self.into_temp(
            RValue::Binary(BinOp::Ne, raw, Operand::Const(Const::Int(0))),
            Ty::Bool,
            Repr::Int,
        );
        self.emit(StmtKind::Assign(Place::Local(out), RValue::Use(found)));
        self.terminate(Term::Goto(join_bb));
        self.start(join_bb);
        Ok(Operand::Copy(Place::Local(out)))
    }

    /// Delete `key` from an `open` class's overflow record if allocated.
    pub(in crate::build) fn class_rest_delete(&mut self, object: &Operand, class: &str, key: Operand) -> R<()> {
        let rest = self.class_rest_of(object, class)?;
        let has = self.into_temp(RValue::Binary(BinOp::Ne, rest.clone(), Operand::Const(Const::Undef)), Ty::Bool, Repr::Int);
        let (hit, join) = (self.fresh(), self.fresh());
        self.terminate(Term::If { cond: has, then: hit, else_: join });
        self.start(hit);
        let record = crate::infer::rest_ty().inner().clone();
        let (rv, _, _) = self.convert(RValue::Use(rest), crate::infer::rest_ty(), Repr::F64, &record, Repr::F64);
        let dict = self.into_temp(rv, record, Repr::F64);
        let del = self.rt_call("ts_map_delete", vec![dict, Operand::Const(Const::F64(0)), key], Ty::Bool, Repr::Int);
        self.emit(StmtKind::Eval(del));
        self.terminate(Term::Goto(join));
        self.start(join);
        Ok(())
    }

    fn class_is_js(&self, class: &str) -> bool {
        self.a
            .class_declarations
            .get(class)
            .is_some_and(|(file, _, _)| self.graph.unit(*file).program.source_type.is_javascript())
    }

    /// Partition `cls`'s declared fields and setters into those that must be
    /// checked on `cls` itself vs those inherited identically from `base`.
    #[expect(clippy::type_complexity)]
    fn class_own_set_members(
        &self,
        cls: &str,
    ) -> (Option<String>, Vec<(usize, crate::infer::Field)>, Vec<(String, FnSig)>) {
        let info = &self.a.classes[cls];
        let is_js = self.class_is_js(cls);
        let delegate_base = info.base.clone().filter(|b| {
            self.a.classes.contains_key(b)
                && !self.a.unbuilt_classes.contains(b)
                && self.class_is_js(b) == is_js
        });
        let base_info = delegate_base.as_deref().map(|b| &self.a.classes[b]);
        let mut own_fields = Vec::new();
        for (index, field) in info.fields.iter().enumerate() {
            if field.name.starts_with('#') || field.name.starts_with("@@") || field.name.starts_with('\0') {
                continue;
            }
            if let Some(bi) = base_info
                && bi
                    .fields
                    .get(index)
                    .is_some_and(|bf| bf.name == field.name && bf.ty == field.ty && bf.repr == field.repr)
            {
                continue;
            }
            own_fields.push((index, field.clone()));
        }
        let mut own_setters = Vec::new();
        for (sname, st) in &info.setters {
            if sname.starts_with('#') || sname.starts_with("@@") {
                continue;
            }
            if info.fields.iter().any(|f| f.name == *sname) {
                continue;
            }
            if let (Some(base), Some(bi)) = (delegate_base.as_deref(), base_info)
                && !bi
                    .abstract_members
                    .iter()
                    .any(|s| matches!(s, crate::infer::VSlot::Set(n) if n == sname))
                && let Some(bst) = bi.setters.get(sname)
                && st.params.first() == bst.params.first()
                && st.param_repr.first() == bst.param_repr.first()
            {
                let member = crate::infer::VSlot::Set(sname.clone());
                let same_dispatch = self.virtual_slot(base, &member).is_some()
                    || (self.virtual_slot(cls, &member).is_none()
                        && self.exact_impl(cls, &member) == self.exact_impl(base, &member)
                        && st.ll_name == bst.ll_name);
                if same_dispatch {
                    continue;
                }
            }
            own_setters.push((sname.clone(), st.clone()));
        }
        (delegate_base, own_fields, own_setters)
    }

    /// Outlined per-exact-class declared property setter returning `bool`
    /// (`true` if a declared field or setter matched, `false` otherwise).
    /// Checks only `cls`'s own/overridden fields and setters and delegates
    /// inherited members to `base`'s exact setter, eliminating quadratic
    /// duplication across deep/wide class hierarchies.
    fn class_exact_declared_setter(&mut self, class: &str) -> R<Option<(String, String)>> {
        let mut cur = class.to_string();
        let (delegate_base, own_fields, own_setters) = loop {
            let (base, fields, setters) = self.class_own_set_members(&cur);
            if fields.is_empty() && setters.is_empty() {
                if let Some(base) = base {
                    cur = base;
                    continue;
                }
                return Ok(None);
            }
            break (base, fields, setters);
        };
        let name = format!("ts.class.eset.{cur}");
        if self.lifted.contains(&name) {
            return Ok(Some((name, cur)));
        }
        let base_target = match &delegate_base {
            Some(base) => self.class_exact_declared_setter(base)?,
            None => None,
        };
        if !self.lifted.insert(name.clone()) {
            return Ok(Some((name, cur)));
        }
        let saved = self.swap_out();
        self.body = Body::new(name.clone(), (Ty::Bool, Repr::Int));
        self.body.small = true;
        let object = self.body.new_local(Ty::Class(cur.clone()), Repr::F64, None);
        let key_l = self.body.new_local(Ty::Str, Repr::F64, None);
        let value_l = self.body.new_local(Ty::Unknown, Repr::F64, None);
        self.body.params.extend([object, key_l, value_l]);
        let entry = self.fresh();
        self.start_entry(entry);
        let prev_js_nullable = self.js_nullable_narrow.replace(self.class_is_js(&cur));
        #[expect(clippy::redundant_closure_call)]
        let built = (|| -> R<()> {
            let recv = Operand::Copy(Place::Local(object));
            let key = Operand::Copy(Place::Local(key_l));
            let value = Operand::Copy(Place::Local(value_l));
            let owner = FieldOwner::Class(cur.clone());
            for (index, field) in own_fields {
                let fname = Operand::Const(Const::Str(self.intern(&field.name)));
                let same = self.rt_call("ts_str_eq", vec![key.clone(), fname], Ty::Bool, Repr::Int);
                let same = self.into_temp(same, Ty::Bool, Repr::Int);
                let (found, next) = (self.fresh(), self.fresh());
                self.terminate(Term::If { cond: same, then: found, else_: next });
                self.start(found);
                match self.narrowed_slot(RValue::Use(value.clone()), &field.ty, field.repr) {
                    Ok(held_val) => {
                        self.emit(StmtKind::Assign(
                            Place::Field { base: object, index: index as u32, owner: owner.clone() },
                            RValue::Use(held_val),
                        ));
                        self.terminate(Term::Return(Some(Operand::Const(Const::Bool(true)))));
                    }
                    Err(_) => {
                        let refuse = self.rt_call("ts_unknown_cast", vec![], Ty::Void, Repr::Int);
                        self.emit(StmtKind::Eval(refuse));
                        self.terminate(Term::Unreachable);
                    }
                }
                self.start(next);
            }
            for (sname, st) in own_setters {
                let fname = Operand::Const(Const::Str(self.intern(&sname)));
                let same = self.rt_call("ts_str_eq", vec![key.clone(), fname], Ty::Bool, Repr::Int);
                let same = self.into_temp(same, Ty::Bool, Repr::Int);
                let (found, next) = (self.fresh(), self.fresh());
                self.terminate(Term::If { cond: same, then: found, else_: next });
                self.start(found);
                let want = st.params.first().cloned().unwrap_or(Ty::Unknown);
                let wr = st.param_repr.first().copied().unwrap_or(Repr::F64);
                match self.narrowed_slot(RValue::Use(value.clone()), &want, wr) {
                    Ok(held_val) => {
                        let member = crate::infer::VSlot::Set(sname);
                        let rv = match self.virtual_slot(&cur, &member) {
                            Some(slot) => self.call_with(
                                Callee::Virtual { recv: recv.clone(), class: cur.clone(), slot },
                                vec![recv.clone(), held_val],
                                Ty::Void,
                                Repr::Int,
                            ),
                            None => {
                                let sym = self.exact_impl(&cur, &member).unwrap_or_else(|| st.ll_name.clone());
                                self.user_call(sym, vec![recv.clone(), held_val], Ty::Void, Repr::Int)
                            }
                        };
                        self.emit(StmtKind::Eval(rv));
                        self.terminate(Term::Return(Some(Operand::Const(Const::Bool(true)))));
                    }
                    Err(_) => {
                        let refuse = self.rt_call("ts_unknown_cast", vec![], Ty::Void, Repr::Int);
                        self.emit(StmtKind::Eval(refuse));
                        self.terminate(Term::Unreachable);
                    }
                }
                self.start(next);
            }
            if let Some((base_fn, base_cls)) = base_target {
                let (cv, ct, cr) = self.convert(
                    RValue::Use(recv),
                    Ty::Class(cur.clone()),
                    Repr::F64,
                    &Ty::Class(base_cls),
                    Repr::F64,
                );
                let base_obj = self.materialise(cv, ct, cr);
                let hit = self.user_call(base_fn, vec![base_obj, key, value], Ty::Bool, Repr::Int);
                let hit = self.into_temp(hit, Ty::Bool, Repr::Int);
                self.terminate(Term::Return(Some(hit)));
            } else {
                self.terminate(Term::Return(Some(Operand::Const(Const::Bool(false)))));
            }
            Ok(())
        })();
        self.js_nullable_narrow = prev_js_nullable;
        let body = std::mem::replace(&mut self.body, Body::new(String::new(), (Ty::Void, Repr::Int)));
        self.swap_in(saved);
        if let Err(e) = built {
            self.lifted.remove(&name);
            return Err(e);
        }
        self.extra.push(body);
        Ok(Some((name, cur)))
    }

    /// Try writing a dynamically-named property onto a class's declared fields
    /// or setters. Returns early (`Term::Return(None)`) when matched; falls
    /// through to the caller's continuation block when no declared member matches.
    fn class_declared_set(&mut self, recv: &Operand, class: &str, key: &Operand, value: &Operand) -> R<()> {
        self.each_class_layout(recv, class, false, |b, held| {
            let Some((setter, target_cls)) = b.class_exact_declared_setter(held)? else {
                return Ok(());
            };
            let (cv, ct, cr) = b.convert(
                RValue::Use(recv.clone()),
                Ty::Class(class.to_string()),
                Repr::F64,
                &Ty::Class(target_cls),
                Repr::F64,
            );
            let target_obj = b.materialise(cv, ct, cr);
            let matched = b.user_call(setter, vec![target_obj, key.clone(), value.clone()], Ty::Bool, Repr::Int);
            let matched = b.into_temp(matched, Ty::Bool, Repr::Int);
            let (done, miss) = (b.fresh(), b.fresh());
            b.terminate(Term::If { cond: matched, then: done, else_: miss });
            b.start(done);
            b.terminate(Term::Return(None));
            b.start(miss);
            Ok(())
        })
    }

    /// Dynamic property setter for an `open` class: checks declared fields and
    /// setters first (fixed-offset fast path), then stores into `class_rest_slot`.
    pub(in crate::build) fn class_setter(&mut self, class: &str) -> R<String> {
        if let Some(name) = self.class_setters.get(class) {
            return Ok(name.clone());
        }
        let name = format!("ts.class.set.{}", self.class_setters.len());
        self.class_setters.insert(class.to_string(), name.clone());
        let saved = self.swap_out();
        self.body = Body::new(name.clone(), (Ty::Void, Repr::Int));
        self.body.small = true;
        let object = self.body.new_local(Ty::Class(class.to_string()), Repr::F64, None);
        let key = self.body.new_local(Ty::Str, Repr::F64, None);
        let value = self.body.new_local(Ty::Unknown, Repr::F64, None);
        self.body.params.extend([object, key, value]);
        let entry = self.fresh();
        self.start_entry(entry);
        let built = (|| -> R<()> {
            let recv = Operand::Copy(Place::Local(object));
            let (key, value) = (Operand::Copy(Place::Local(key)), Operand::Copy(Place::Local(value)));
            self.class_declared_set(&recv, class, &key, &value)?;
            let rest = self.open_class_rest(&recv, class)?;
            self.dict_set(rest, key, value);
            self.terminate(Term::Return(None));
            Ok(())
        })();
        let body = std::mem::replace(&mut self.body, Body::new(String::new(), (Ty::Void, Repr::Int)));
        self.swap_in(saved);
        built?;
        self.extra.push(body);
        Ok(name)
    }

    /// Dynamic property write `any.prop = v` / `any[k] = v` dispatched through
    /// a lazily-emitted closed-world helper `ts.unknown.set`.
    pub(in crate::build) fn unknown_member_write(
        &mut self,
        target: &Operand,
        key: Operand,
        value: Operand,
        _span: Span,
    ) -> R<()> {
        let setter = self.unknown_setter()?;
        let call = self.user_call(setter, vec![target.clone(), key, value], Ty::Void, Repr::Int);
        self.emit(StmtKind::Eval(call));
        Ok(())
    }

    /// Fast numeric-index write `any[idx] = value` avoiding `number -> string -> ts_index_key`
    /// round-trips on `Array` and `TypedArray` receivers.
    pub(in crate::build) fn unknown_member_write_idx(
        &mut self,
        target: &Operand,
        index: Operand,
        value: Operand,
        _span: Span,
    ) -> R<()> {
        let setter = self.unknown_idx_setter()?;
        let call = self.user_call(setter, vec![target.clone(), index, value], Ty::Void, Repr::Int);
        self.emit(StmtKind::Eval(call));
        Ok(())
    }

    /// Unboxed numeric variant of `unknown_member_write_idx`: writes `f64`
    /// directly into `number[]` and `TypedArray` receivers without heap-boxing
    /// non-dyadic doubles to `unknown`.
    pub(in crate::build) fn unknown_member_write_idx_num(
        &mut self,
        target: &Operand,
        index: Operand,
        value: Operand,
        _span: Span,
    ) -> R<()> {
        let setter = self.unknown_idx_num_setter()?;
        let call = self.user_call(setter, vec![target.clone(), index, value], Ty::Void, Repr::Int);
        self.emit(StmtKind::Eval(call));
        Ok(())
    }

    pub(in crate::build) fn shape_declared_setter(&mut self, shape: u32) -> R<String> {
        if let Some(name) = self.shape_declared_setters.get(&shape) {
            return Ok(name.clone());
        }
        let name = format!("ts.shape.set.{}", self.shape_declared_setters.len());
        self.shape_declared_setters.insert(shape, name.clone());
        let saved = self.swap_out();
        self.body = Body::new(name.clone(), (Ty::Void, Repr::Int));
        self.body.small = true;
        let object = self.body.new_local(Ty::Shape(shape), Repr::F64, None);
        let key = self.body.new_local(Ty::Str, Repr::F64, None);
        let value = self.body.new_local(Ty::Unknown, Repr::F64, None);
        self.body.params.extend([object, key, value]);
        let entry = self.fresh();
        self.start_entry(entry);
        let built: R<()> = {
            let key = Operand::Copy(Place::Local(key));
            let value = Operand::Copy(Place::Local(value));
            let fields = self.a.shapes[shape as usize].fields.clone();
            let owner = FieldOwner::Shape(shape);
            for (index, field) in fields.iter().enumerate() {
                if field.name.starts_with("__get_") || field.name.starts_with("__set_") {
                    continue;
                }
                let fname = Operand::Const(Const::Str(self.intern(&field.name)));
                let same = self.rt_call("ts_str_eq", vec![key.clone(), fname], Ty::Bool, Repr::Int);
                let same = self.into_temp(same, Ty::Bool, Repr::Int);
                let (found, next) = (self.fresh(), self.fresh());
                self.terminate(Term::If { cond: same, then: found, else_: next });
                self.start(found);
                match self.narrowed_slot(RValue::Use(value.clone()), &field.ty, field.repr) {
                    Ok(held_val) => {
                        self.emit(StmtKind::Assign(
                            Place::Field { base: object, index: index as u32, owner: owner.clone() },
                            RValue::Use(held_val),
                        ));
                        let mark = self.rt_call(
                            "ts_obj_mark_traced",
                            vec![Operand::Copy(Place::Local(object)), value.clone()],
                            Ty::Void,
                            Repr::Int,
                        );
                        self.emit(StmtKind::Eval(mark));
                        self.terminate(Term::Return(None));
                    }
                    Err(_) => {
                        let refuse = self.rt_call("ts_unknown_cast", vec![], Ty::Void, Repr::Int);
                        self.emit(StmtKind::Eval(refuse));
                        self.terminate(Term::Unreachable);
                    }
                }
                self.start(next);
            }
            self.terminate(Term::Return(None));
            Ok(())
        };
        let body = std::mem::replace(&mut self.body, Body::new(String::new(), (Ty::Void, Repr::Int)));
        self.swap_in(saved);
        built?;
        self.extra.push(body);
        Ok(name)
    }

    pub(in crate::build) fn class_declared_setter(&mut self, class: &str) -> R<String> {
        if let Some(name) = self.class_declared_setters.get(class) {
            return Ok(name.clone());
        }
        let name = format!("ts.class.dset.{}", self.class_declared_setters.len());
        self.class_declared_setters.insert(class.to_string(), name.clone());
        let saved = self.swap_out();
        self.body = Body::new(name.clone(), (Ty::Void, Repr::Int));
        self.body.small = true;
        let object = self.body.new_local(Ty::Class(class.to_string()), Repr::F64, None);
        let key = self.body.new_local(Ty::Str, Repr::F64, None);
        let value = self.body.new_local(Ty::Unknown, Repr::F64, None);
        self.body.params.extend([object, key, value]);
        let entry = self.fresh();
        self.start_entry(entry);
        let built = (|| -> R<()> {
            let obj_op = Operand::Copy(Place::Local(object));
            let key_op = Operand::Copy(Place::Local(key));
            let val_op = Operand::Copy(Place::Local(value));
            self.class_declared_set(&obj_op, class, &key_op, &val_op)?;
            self.terminate(Term::Return(None));
            Ok(())
        })();
        let body = std::mem::replace(&mut self.body, Body::new(String::new(), (Ty::Void, Repr::Int)));
        self.swap_in(saved);
        built?;
        self.extra.push(body);
        Ok(name)
    }

    fn unknown_idx_num_setter(&mut self) -> R<String> {
        if let Some(name) = &self.unknown_idx_num_setter {
            return Ok(name.clone());
        }
        let name = "ts.unknown.set_idx_num".to_string();
        self.unknown_idx_num_setter = Some(name.clone());
        if self.defer_witnesses {
            self.defer_helper(crate::build::DeferredHelper::UnknownIdxNumSetter {
                name: name.clone(),
            });
            return Ok(name);
        }
        match self.build_unknown_idx_num_setter_body(&name) {
            Ok(body) => {
                self.extra.push(body);
                Ok(name)
            }
            Err(e) => {
                self.unknown_idx_num_setter = None;
                Err(e)
            }
        }
    }

    pub(in crate::build) fn build_unknown_idx_num_setter_body(&mut self, name: &str) -> R<Body> {
        let str_setter = self.unknown_setter()?;
        let saved = self.swap_out();
        self.body = Body::new(name.to_string(), (Ty::Void, Repr::Int));
        self.body.small = true;
        let target = self.body.new_local(Ty::Unknown, Repr::F64, None);
        let index = self.body.new_local(Ty::Num, Repr::Int, None);
        let value = self.body.new_local(Ty::Num, Repr::F64, None);
        self.body.params.extend([target, index, value]);
        let entry = self.fresh();
        self.start_entry(entry);
        let built = (|| -> R<()> {
            let whole = Operand::Copy(Place::Local(target));
            let idx = Operand::Copy(Place::Local(index));
            let num = Operand::Copy(Place::Local(value));
            let missing = self.is_nullish(whole.clone(), &Ty::Unknown);
            let (gone, ok) = (self.fresh(), self.fresh());
            self.terminate(Term::If { cond: missing, then: gone, else_: ok });
            self.start(gone);
            let is_undef = self.is_undefined(whole.clone(), &Ty::Unknown);
            let is_null = self.into_temp(RValue::Unary(UnOp::Not, is_undef), Ty::Bool, Repr::Int);
            let key_str = self.rt_call("ts_int_to_str", vec![idx.clone()], Ty::Str, Repr::F64);
            let key_str = self.into_temp(key_str, Ty::Str, Repr::F64);
            let throw = self.rt_call("ts_null_write", vec![is_null, key_str], Ty::Void, Repr::Int);
            self.emit(StmtKind::Eval(throw));
            self.terminate(Term::Unreachable);
            self.start(ok);
            let fallback = self.fresh();
            let done = self.fresh();
            let got_tag = self.into_temp(RValue::SumTag(whole.clone()), Ty::Num, Repr::Int);
            if let Some((slot, arr_tag)) = self.a.slot_of(&Ty::Unknown, &Ty::Array(Arc::new(Ty::Unknown))) {
                let is_arr = self.into_temp(
                    RValue::Binary(BinOp::Eq, got_tag.clone(), Operand::Const(Const::Int(i64::from(arr_tag)))),
                    Ty::Bool,
                    Repr::Int,
                );
                let (arr_arm, next_chk) = (self.fresh(), self.fresh());
                self.terminate(Term::If { cond: is_arr, then: arr_arm, else_: next_chk });
                self.start(arr_arm);
                let held = self.into_temp(
                    RValue::SumGet { value: whole.clone(), ty: Ty::Array(Arc::new(Ty::Unknown)), slot },
                    Ty::Array(Arc::new(Ty::Unknown)),
                    Repr::F64,
                );
                let call = self.rt_call("ts_array_store_num", vec![held, idx.clone(), num.clone()], Ty::Void, Repr::Int);
                self.emit(StmtKind::Eval(call));
                self.terminate(Term::Goto(done));
                self.start(next_chk);
            }
            if let Some((_, desc_tag)) = self.a.slot_of(&Ty::Unknown, &Ty::Described) {
                let is_desc = self.into_temp(
                    RValue::Binary(BinOp::Eq, got_tag, Operand::Const(Const::Int(i64::from(desc_tag)))),
                    Ty::Bool,
                    Repr::Int,
                );
                let desc_arm = self.fresh();
                self.terminate(Term::If { cond: is_desc, then: desc_arm, else_: fallback });
                self.start(desc_arm);
                self.desc_switch(
                    &whole,
                    None,
                    done,
                    |_, t| matches!(t, Ty::TypedArray(p) if !p.is_big()),
                    |b, object, holder| {
                        let Ty::TypedArray(prim) = *holder else { return Ok(()) };
                        let Some(base) = object.local() else { return Ok(()) };
                        let len = b.into_temp(RValue::Len(object), Ty::Num, Repr::Int);
                        let high = b.into_temp(RValue::Binary(BinOp::Lt, idx.clone(), len), Ty::Bool, Repr::Int);
                        let (store, skip) = (b.fresh(), b.fresh());
                        b.terminate(Term::If { cond: high, then: store, else_: skip });
                        b.start(store);
                        let elem = b.to_elem(prim, num.clone());
                        b.emit(StmtKind::Assign(Place::Index { base, index: Box::new(idx.clone()) }, RValue::Use(elem)));
                        b.terminate(Term::Goto(skip));
                        b.start(skip);
                        Ok(())
                    },
                )?;
                self.terminate(Term::Goto(fallback));
            } else {
                self.terminate(Term::Goto(fallback));
            }
            self.start(fallback);
            let key_str = self.rt_call("ts_int_to_str", vec![idx], Ty::Str, Repr::F64);
            let key_str = self.into_temp(key_str, Ty::Str, Repr::F64);
            let (bv, bt, br) = self.convert(RValue::Use(num), Ty::Num, Repr::F64, &Ty::Unknown, Repr::F64);
            let boxed = self.materialise(bv, bt, br);
            let call = self.user_call(str_setter, vec![whole, key_str, boxed], Ty::Void, Repr::Int);
            self.emit(StmtKind::Eval(call));
            self.terminate(Term::Goto(done));
            self.start(done);
            self.terminate(Term::Return(None));
            Ok(())
        })();
        let body = std::mem::replace(&mut self.body, Body::new(String::new(), (Ty::Void, Repr::Int)));
        self.swap_in(saved);
        built?;
        Ok(body)
    }

    fn unknown_idx_setter(&mut self) -> R<String> {
        if let Some(name) = &self.unknown_idx_setter {
            return Ok(name.clone());
        }
        let name = "ts.unknown.set_idx".to_string();
        self.unknown_idx_setter = Some(name.clone());
        if self.defer_witnesses {
            self.defer_helper(crate::build::DeferredHelper::UnknownIdxSetter {
                name: name.clone(),
            });
            return Ok(name);
        }
        match self.build_unknown_idx_setter_body(&name) {
            Ok(body) => {
                self.extra.push(body);
                Ok(name)
            }
            Err(e) => {
                self.unknown_idx_setter = None;
                Err(e)
            }
        }
    }

    pub(in crate::build) fn build_unknown_idx_setter_body(&mut self, name: &str) -> R<Body> {
        let str_setter = self.unknown_setter()?;
        let saved = self.swap_out();
        self.body = Body::new(name.to_string(), (Ty::Void, Repr::Int));
        self.body.small = true;
        let target = self.body.new_local(Ty::Unknown, Repr::F64, None);
        let index = self.body.new_local(Ty::Num, Repr::Int, None);
        let value = self.body.new_local(Ty::Unknown, Repr::F64, None);
        self.body.params.extend([target, index, value]);
        let entry = self.fresh();
        self.start_entry(entry);
        let built = (|| -> R<()> {
            let span = self.span;
            let whole = Operand::Copy(Place::Local(target));
            let idx = Operand::Copy(Place::Local(index));
            let value = Operand::Copy(Place::Local(value));
            let num_tag = self.a.tagged_slots(&Ty::Unknown)
                .and_then(|slots| slots.into_iter().find(|(_, s, _)| *s == crate::ty::SumSlot::Box).map(|(_, _, t)| t));
            let missing = self.is_nullish(whole.clone(), &Ty::Unknown);
            let (gone, ok) = (self.fresh(), self.fresh());
            self.terminate(Term::If { cond: missing, then: gone, else_: ok });
            self.start(gone);
            let is_undef = self.is_undefined(whole.clone(), &Ty::Unknown);
            let is_null = self.into_temp(RValue::Unary(UnOp::Not, is_undef), Ty::Bool, Repr::Int);
            let key_str = self.rt_call("ts_int_to_str", vec![idx.clone()], Ty::Str, Repr::F64);
            let key_str = self.into_temp(key_str, Ty::Str, Repr::F64);
            let throw = self.rt_call("ts_null_write", vec![is_null, key_str], Ty::Void, Repr::Int);
            self.emit(StmtKind::Eval(throw));
            self.terminate(Term::Unreachable);
            self.start(ok);
            let fallback = self.fresh();
            let done = self.fresh();
            let got_tag = self.into_temp(RValue::SumTag(whole.clone()), Ty::Num, Repr::Int);
            let mut next_chk = self.fresh();
            if let Some((slot, arr_tag)) = self.a.slot_of(&Ty::Unknown, &Ty::Array(Arc::new(Ty::Unknown))) {
                let is_arr = self.into_temp(
                    RValue::Binary(BinOp::Eq, got_tag.clone(), Operand::Const(Const::Int(i64::from(arr_tag)))),
                    Ty::Bool,
                    Repr::Int,
                );
                let arr_arm = self.fresh();
                self.terminate(Term::If { cond: is_arr, then: arr_arm, else_: next_chk });
                self.start(arr_arm);
                let held = self.into_temp(
                    RValue::SumGet { value: whole.clone(), ty: Ty::Array(Arc::new(Ty::Unknown)), slot },
                    Ty::Array(Arc::new(Ty::Unknown)),
                    Repr::F64,
                );
                let call = self.rt_call("ts_array_store_unknown", vec![held, idx.clone(), value.clone()], Ty::Void, Repr::Int);
                self.emit(StmtKind::Eval(call));
                self.terminate(Term::Goto(done));
                self.start(next_chk);
                next_chk = self.fresh();
            }
            if let Some((_, desc_tag)) = self.a.slot_of(&Ty::Unknown, &Ty::Described) {
                let is_desc = self.into_temp(
                    RValue::Binary(BinOp::Eq, got_tag, Operand::Const(Const::Int(i64::from(desc_tag)))),
                    Ty::Bool,
                    Repr::Int,
                );
                let desc_arm = self.fresh();
                self.terminate(Term::If { cond: is_desc, then: desc_arm, else_: fallback });
                self.start(desc_arm);
                self.desc_switch(
                    &whole,
                    None,
                    done,
                    |_, t| matches!(t, Ty::TypedArray(p) if !p.is_big()),
                    |b, object, holder| {
                        let Ty::TypedArray(prim) = *holder else { return Ok(()) };
                        let Some(base) = object.local() else { return Ok(()) };
                        let len = b.into_temp(RValue::Len(object), Ty::Num, Repr::Int);
                        let high = b.into_temp(RValue::Binary(BinOp::Lt, idx.clone(), len), Ty::Bool, Repr::Int);
                        let (store, skip) = (b.fresh(), b.fresh());
                        b.terminate(Term::If { cond: high, then: store, else_: skip });
                        b.start(store);
                        let num = if let Some(nt) = num_tag {
                            let n_out = b.temp(Ty::Num, Repr::F64);
                            let vtag = b.into_temp(RValue::SumTag(value.clone()), Ty::Num, Repr::Int);
                            let is_num = b.into_temp(
                                RValue::Binary(BinOp::Eq, vtag, Operand::Const(Const::Int(i64::from(nt)))),
                                Ty::Bool,
                                Repr::Int,
                            );
                            let (fast_n, slow_n, join_n) = (b.fresh(), b.fresh(), b.fresh());
                            b.terminate(Term::If { cond: is_num, then: fast_n, else_: slow_n });
                            b.start(fast_n);
                            b.emit(StmtKind::Assign(
                                Place::Local(n_out),
                                RValue::SumGet { value: value.clone(), ty: Ty::Num, slot: crate::ty::SumSlot::Box },
                            ));
                            b.terminate(Term::Goto(join_n));
                            b.start(slow_n);
                            let (nrv, nt_ty, nr) = b.to_number_op(value.clone(), &Ty::Unknown, Repr::F64, Repr::F64, span)?;
                            let nv = b.materialise(nrv, nt_ty, nr);
                            b.emit(StmtKind::Assign(Place::Local(n_out), RValue::Use(nv)));
                            b.terminate(Term::Goto(join_n));
                            b.start(join_n);
                            Operand::Copy(Place::Local(n_out))
                        } else {
                            let (nrv, nt_ty, nr) = b.to_number_op(value.clone(), &Ty::Unknown, Repr::F64, Repr::F64, span)?;
                            b.materialise(nrv, nt_ty, nr)
                        };
                        let elem = b.to_elem(prim, num);
                        b.emit(StmtKind::Assign(Place::Index { base, index: Box::new(idx.clone()) }, RValue::Use(elem)));
                        b.terminate(Term::Goto(skip));
                        b.start(skip);
                        Ok(())
                    },
                )?;
                self.terminate(Term::Goto(fallback));
            } else {
                let _ = next_chk;
                self.terminate(Term::Goto(fallback));
            }
            self.start(fallback);
            let key_str = self.rt_call("ts_int_to_str", vec![idx], Ty::Str, Repr::F64);
            let key_str = self.into_temp(key_str, Ty::Str, Repr::F64);
            let call = self.user_call(str_setter, vec![whole, key_str, value], Ty::Void, Repr::Int);
            self.emit(StmtKind::Eval(call));
            self.terminate(Term::Goto(done));
            self.start(done);
            self.terminate(Term::Return(None));
            Ok(())
        })();
        let body = std::mem::replace(&mut self.body, Body::new(String::new(), (Ty::Void, Repr::Int)));
        self.swap_in(saved);
        built?;
        Ok(body)
    }

    pub(in crate::build) fn unknown_setter(&mut self) -> R<String> {
        if let Some(name) = &self.unknown_setter {
            return Ok(name.clone());
        }
        let name = "ts.unknown.set".to_string();
        self.unknown_setter = Some(name.clone());
        if self.defer_witnesses {
            self.defer_helper(crate::build::DeferredHelper::UnknownSetter {
                name: name.clone(),
            });
            return Ok(name);
        }
        match self.build_unknown_setter_body(&name) {
            Ok(body) => {
                self.extra.push(body);
                Ok(name)
            }
            Err(e) => {
                self.unknown_setter = None;
                Err(e)
            }
        }
    }

    pub(in crate::build) fn build_unknown_setter_body(&mut self, name: &str) -> R<Body> {
        let saved = self.swap_out();
        self.body = Body::new(name.to_string(), (Ty::Void, Repr::Int));
        self.body.small = true;
        let target = self.body.new_local(Ty::Unknown, Repr::F64, None);
        let key = self.body.new_local(Ty::Str, Repr::F64, None);
        let value = self.body.new_local(Ty::Unknown, Repr::F64, None);
        self.body.params.extend([target, key, value]);
        let entry = self.fresh();
        self.start_entry(entry);
        let built = (|| -> R<()> {
            let span = self.span;
            let whole = Operand::Copy(Place::Local(target));
            let key = Operand::Copy(Place::Local(key));
            let value = Operand::Copy(Place::Local(value));
            let missing = self.is_nullish(whole.clone(), &Ty::Unknown);
            let (gone, ok) = (self.fresh(), self.fresh());
            self.terminate(Term::If { cond: missing, then: gone, else_: ok });
            self.start(gone);
            let is_undef = self.is_undefined(whole.clone(), &Ty::Unknown);
            let is_null = self.into_temp(RValue::Unary(UnOp::Not, is_undef), Ty::Bool, Repr::Int);
            let throw = self.rt_call("ts_null_write", vec![is_null, key.clone()], Ty::Void, Repr::Int);
            self.emit(StmtKind::Eval(throw));
            self.terminate(Term::Unreachable);
            self.start(ok);
            let (rv, _, _) = self.dispatch_members(whole.clone(), &Ty::Unknown, Ty::Void, Repr::Int, span, |b, held, member| {
                match member {
                    Ty::Dict(_) => {
                        let call = b.rt_call("ts_map_set_str_unknown", vec![held, key.clone(), value.clone()], Ty::Void, Repr::Int);
                        b.emit(StmtKind::Eval(call));
                    }
                    Ty::Array(_) => {
                        let len_name = Operand::Const(Const::Str(b.intern("length")));
                        let is_len = b.rt_call("ts_str_eq", vec![key.clone(), len_name], Ty::Bool, Repr::Int);
                        let is_len = b.into_temp(is_len, Ty::Bool, Repr::Int);
                        let (set_len, check_idx, done) = (b.fresh(), b.fresh(), b.fresh());
                        b.terminate(Term::If { cond: is_len, then: set_len, else_: check_idx });
                        b.start(set_len);
                        let (nrv, nt, nr) = b.to_number_op(value.clone(), &Ty::Unknown, Repr::F64, Repr::F64, span)?;
                        let num = b.materialise(nrv, nt, nr);
                        let call = b.rt_call("ts_array_set_length", vec![held.clone(), num], Ty::Void, Repr::Int);
                        b.emit(StmtKind::Eval(call));
                        b.terminate(Term::Goto(done));
                        b.start(check_idx);
                        let idx = b.rt_call("ts_index_key", vec![key.clone()], Ty::Num, Repr::Int);
                        let idx = b.into_temp(idx, Ty::Num, Repr::Int);
                        let nonneg = b.into_temp(RValue::Binary(BinOp::Ge, idx.clone(), Operand::Const(Const::Int(0))), Ty::Bool, Repr::Int);
                        let do_store = b.fresh();
                        b.terminate(Term::If { cond: nonneg, then: do_store, else_: done });
                        b.start(do_store);
                        let call = b.rt_call("ts_array_store_unknown", vec![held, idx, value.clone()], Ty::Void, Repr::Int);
                        b.emit(StmtKind::Eval(call));
                        b.terminate(Term::Goto(done));
                        b.start(done);
                    }
                    Ty::Described => {
                        let join = b.fresh();
                        let writable_statics = |a: &Analysis, class: &str| -> Vec<String> {
                            a.classes
                                .get(class)
                                .map(|info| {
                                    info.statics
                                        .iter()
                                        .filter(|f| !f.name.starts_with('#') && !f.name.starts_with("@@"))
                                        .map(|f| f.name.clone())
                                        .chain(
                                            info.static_setters
                                                .keys()
                                                .filter(|n| !n.starts_with('#') && !n.starts_with("@@"))
                                                .cloned(),
                                        )
                                        .filter(|sname| {
                                            let arms = a.static_arms(class, sname, true, false);
                                            !arms.is_empty()
                                                && !arms.iter().any(|arm| match &arm.target {
                                                    crate::infer::StaticTarget::Global { owner, .. }
                                                    | crate::infer::StaticTarget::Slot { owner, .. } => {
                                                        arm.classes.iter().any(|k| k != owner)
                                                    }
                                                    _ => false,
                                                })
                                        })
                                        .collect()
                                })
                                .unwrap_or_default()
                        };
                        let admits = |t: &Ty| {
                            matches!(
                                t,
                                Ty::Shape(_)
                                    | Ty::Class(_)
                                    | Ty::TypedArray(_)
                                    | Ty::Fn(_)
                                    | Ty::Module(crate::loader::Dep::Builtin("globalThis"))
                            )
                        };
                        let is_plain_fn = |a: &Analysis, t: &Ty| -> bool {
                            matches!(
                                t,
                                Ty::Fn(sig)
                                    if crate::infer::class_constructed(sig)
                                        .is_none_or(|c| writable_statics(a, &c).is_empty())
                            )
                        };
                        // Collapse all plain non-constructor (and static-less) `Ty::Fn(_)`
                        // arms onto one shared `ts_function_property_set` block instead of
                        // emitting hundreds of identical blocks.
                        let id = b.into_temp(RValue::DescId(whole.clone()), Ty::Num, Repr::Int);
                        let matched: Vec<(i64, Ty)> = b
                            .all_described_ids()
                            .filter(|(_, ty)| b.desc_allowed(ty) && admits(ty))
                            .map(|(i, ty)| (i, ty.clone()))
                            .collect();
                        let mut arms: Vec<(Const, BlockId)> = Vec::new();
                        let mut plan: Vec<(BlockId, Ty)> = Vec::new();
                        let mut fn_block: Option<BlockId> = None;
                        for (id_val, ty) in matched {
                            if is_plain_fn(b.a, &ty) {
                                let blk = *fn_block.get_or_insert_with(|| b.fresh());
                                arms.push((Const::Int(id_val), blk));
                            } else {
                                let blk = b.fresh();
                                arms.push((Const::Int(id_val), blk));
                                plan.push((blk, ty));
                            }
                        }
                        b.terminate(Term::Switch { scrutinee: id, arms, default: join });
                        if let Some(fb) = fn_block {
                            b.start(fb);
                            let any_fn = Ty::Fn(Arc::new(crate::ty::FnTy::any_fn()));
                            let raw = RValue::SumGet {
                                value: whole.clone(),
                                ty: any_fn.clone(),
                                slot: crate::ty::SumSlot::Desc,
                            };
                            let object = b.into_temp(raw, any_fn, Repr::F64);
                            let call = b.rt_call(
                                "ts_function_property_set",
                                vec![object, key.clone(), value.clone(), Operand::Const(Const::ElemOps(Ty::Unknown))],
                                Ty::Void,
                                Repr::Int,
                            );
                            b.emit(StmtKind::Eval(call));
                            b.terminate(Term::Goto(join));
                        }
                        for (blk, holder) in plan {
                            b.start(blk);
                            let raw = RValue::SumGet {
                                value: whole.clone(),
                                ty: holder.clone(),
                                slot: crate::ty::SumSlot::Desc,
                            };
                            let object = b.into_temp(raw, holder.clone(), Repr::F64);
                            match &holder {
                                Ty::TypedArray(prim) if !prim.is_big() => {
                                    let prim = *prim;
                                    if let Some(base) = object.local() {
                                        let idx = b.rt_call("ts_index_key", vec![key.clone()], Ty::Num, Repr::Int);
                                        let idx = b.into_temp(idx, Ty::Num, Repr::Int);
                                        let len = b.into_temp(RValue::Len(object), Ty::Num, Repr::Int);
                                        let low = b.into_temp(RValue::Binary(BinOp::Ge, idx.clone(), Operand::Const(Const::Int(0))), Ty::Bool, Repr::Int);
                                        let high = b.into_temp(RValue::Binary(BinOp::Lt, idx.clone(), len), Ty::Bool, Repr::Int);
                                        let inside = b.into_temp(RValue::Binary(BinOp::BitAnd, low, high), Ty::Bool, Repr::Int);
                                        let (store, skip) = (b.fresh(), b.fresh());
                                        b.terminate(Term::If { cond: inside, then: store, else_: skip });
                                        b.start(store);
                                        let (nrv, nt, nr) = b.to_number_op(value.clone(), &Ty::Unknown, Repr::F64, Repr::F64, span)?;
                                        let num = b.materialise(nrv, nt, nr);
                                        let elem = b.to_elem(prim, num);
                                        b.emit(StmtKind::Assign(Place::Index { base, index: Box::new(idx) }, RValue::Use(elem)));
                                        b.terminate(Term::Goto(skip));
                                        b.start(skip);
                                    }
                                }
                                Ty::Shape(shape) => {
                                    let shape = *shape;
                                    if crate::infer::shape_rest_slot(b.a, shape).is_some() {
                                        let setter = b.layout_setter(shape)?;
                                        let call = b.user_call(setter, vec![object, key.clone(), value.clone()], Ty::Void, Repr::Int);
                                        b.emit(StmtKind::Eval(call));
                                    } else if !b.a.shapes[shape as usize].fields.is_empty() {
                                        let setter = b.shape_declared_setter(shape)?;
                                        let call = b.user_call(setter, vec![object, key.clone(), value.clone()], Ty::Void, Repr::Int);
                                        b.emit(StmtKind::Eval(call));
                                    }
                                }
                                Ty::Class(class) => {
                                    if crate::infer::class_rest_slot(b.a, class).is_some() {
                                        let setter = b.class_setter(class)?;
                                        let call = b.user_call(setter, vec![object, key.clone(), value.clone()], Ty::Void, Repr::Int);
                                        b.emit(StmtKind::Eval(call));
                                    } else {
                                        let setter = b.class_declared_setter(class)?;
                                        let call = b.user_call(setter, vec![object, key.clone(), value.clone()], Ty::Void, Repr::Int);
                                        b.emit(StmtKind::Eval(call));
                                    }
                                }
                                Ty::Fn(sig) => {
                                    if let Some(class) = crate::infer::class_constructed(sig) {
                                        let writable = writable_statics(b.a, &class);
                                        let through = crate::build::statics::Statics::Value(object.clone(), class.clone());
                                        for sname in writable {
                                            let text = Operand::Const(Const::Str(b.intern(&sname)));
                                            let test = b.rt_call("ts_str_eq", vec![key.clone(), text], Ty::Bool, Repr::Int);
                                            let cond = b.into_temp(test, Ty::Bool, Repr::Int);
                                            let (hit, next) = (b.fresh(), b.fresh());
                                            b.terminate(Term::If { cond, then: hit, else_: next });
                                            b.start(hit);
                                            b.static_put(&through, &sname, value.clone(), (Ty::Unknown, Repr::F64), span)?;
                                            b.terminate(Term::Goto(join));
                                            b.start(next);
                                        }
                                    }
                                    let call = b.rt_call(
                                        "ts_function_property_set",
                                        vec![object, key.clone(), value.clone(), Operand::Const(Const::ElemOps(Ty::Unknown))],
                                        Ty::Void,
                                        Repr::Int,
                                    );
                                    b.emit(StmtKind::Eval(call));
                                }
                                Ty::Module(crate::loader::Dep::Builtin("globalThis")) => {
                                    let rec = b.global_record(&Ty::Unknown)?;
                                    let call = b.rt_call(
                                        "ts_map_set_str_unknown",
                                        vec![rec, key.clone(), value.clone()],
                                        Ty::Void,
                                        Repr::Int,
                                    );
                                    b.emit(StmtKind::Eval(call));
                                }
                                _ => {}
                            }
                            b.terminate(Term::Goto(join));
                        }
                        b.start(join);
                    }
                    _ => {}
                }
                Ok((RValue::Use(Operand::Const(Const::Undef)), Ty::Void, Repr::Int))
            })?;
            self.emit(StmtKind::Eval(rv));
            self.terminate(Term::Return(None));
            Ok(())
        })();
        let body = std::mem::replace(&mut self.body, Body::new(String::new(), (Ty::Void, Repr::Int)));
        self.swap_in(saved);
        built?;
        Ok(body)
    }

    /// Outlined `delete target[key]` over `Ty::Unknown` (string key).
    pub(in crate::build) fn unknown_deleter(&mut self) -> R<String> {
        let name = "ts.unknown.delete".to_string();
        if !self.lifted.insert(name.clone()) {
            return Ok(name);
        }
        if self.defer_witnesses {
            self.defer_helper(crate::build::DeferredHelper::UnknownDeleter { name: name.clone() });
            return Ok(name);
        }
        match self.build_unknown_deleter_body(&name) {
            Ok(body) => {
                self.extra.push(body);
                Ok(name)
            }
            Err(e) => {
                self.lifted.remove(&name);
                Err(e)
            }
        }
    }

    pub(in crate::build) fn build_unknown_deleter_body(&mut self, name: &str) -> R<Body> {
        let saved = self.swap_out();
        self.body = Body::new(name.to_string(), (Ty::Bool, Repr::Int));
        self.body.small = true;
        let target = self.body.new_local(Ty::Unknown, Repr::F64, None);
        let key = self.body.new_local(Ty::Str, Repr::F64, None);
        self.body.params.extend([target, key]);
        let entry = self.fresh();
        self.start_entry(entry);
        let built = (|| -> R<()> {
            let span = self.span;
            let whole = Operand::Copy(Place::Local(target));
            let key = Operand::Copy(Place::Local(key));
            let missing = self.is_nullish(whole.clone(), &Ty::Unknown);
            let (gone, ok) = (self.fresh(), self.fresh());
            self.terminate(Term::If { cond: missing, then: gone, else_: ok });
            self.start(gone);
            let is_undef = self.is_undefined(whole.clone(), &Ty::Unknown);
            let is_null = self.into_temp(RValue::Unary(UnOp::Not, is_undef), Ty::Bool, Repr::Int);
            let throw = self.rt_call("ts_null_write", vec![is_null, key.clone()], Ty::Void, Repr::Int);
            self.emit(StmtKind::Eval(throw));
            self.terminate(Term::Unreachable);
            self.start(ok);
            let (rv, _, _) = self.dispatch_members(
                whole.clone(),
                &Ty::Unknown,
                Ty::Bool,
                Repr::Int,
                span,
                |b, held, member| match member {
                    Ty::Dict(_) => {
                        let rv = b.dict_del_key(
                            held,
                            crate::build::lower::dict::DictKey::Str(key.clone()),
                            span,
                        )?;
                        Ok((rv, Ty::Bool, Repr::Int))
                    }
                    Ty::Array(_) => {
                        let idx = b.rt_call("ts_index_key", vec![key.clone()], Ty::Num, Repr::Int);
                        let idx = b.into_temp(idx, Ty::Num, Repr::Int);
                        let len = b.into_temp(RValue::Len(held.clone()), Ty::Num, Repr::Int);
                        let low = b.into_temp(
                            RValue::Binary(BinOp::Ge, idx.clone(), Operand::Const(Const::Int(0))),
                            Ty::Bool,
                            Repr::Int,
                        );
                        let high = b.into_temp(RValue::Binary(BinOp::Lt, idx.clone(), len), Ty::Bool, Repr::Int);
                        let inside = b.into_temp(RValue::Binary(BinOp::BitAnd, low, high), Ty::Bool, Repr::Int);
                        let (clear_bb, done) = (b.fresh(), b.fresh());
                        b.terminate(Term::If { cond: inside, then: clear_bb, else_: done });
                        b.start(clear_bb);
                        let (urv, _, _) = b.convert(
                            RValue::Use(Operand::Const(Const::Undef)),
                            Ty::Undef,
                            Repr::F64,
                            &Ty::Unknown,
                            Repr::F64,
                        );
                        let undef_unk = b.materialise(urv, Ty::Unknown, Repr::F64);
                        let call = b.rt_call(
                            "ts_array_store_unknown",
                            vec![held, idx, undef_unk],
                            Ty::Void,
                            Repr::Int,
                        );
                        b.emit(StmtKind::Eval(call));
                        b.terminate(Term::Goto(done));
                        b.start(done);
                        Ok((RValue::Use(Operand::Const(Const::Bool(true))), Ty::Bool, Repr::Int))
                    }
                    Ty::Described => {
                        let join = b.fresh();
                        b.desc_switch(
                            &whole,
                            Some(&Ty::Unknown),
                            join,
                            |b, t| match t {
                                Ty::Class(c) => crate::infer::class_rest_slot(b.a, c).is_some(),
                                Ty::Shape(s) => crate::infer::shape_rest_slot(b.a, *s).is_some(),
                                _ => false,
                            },
                            |b, obj, holder| {
                                match holder {
                                    Ty::Class(c) => b.class_rest_delete(&obj, c, key.clone())?,
                                    Ty::Shape(s) => b.rest_delete(&obj, *s, key.clone())?,
                                    _ => {}
                                }
                                Ok(())
                            },
                        )?;
                        b.terminate(Term::Goto(join));
                        b.start(join);
                        Ok((RValue::Use(Operand::Const(Const::Bool(true))), Ty::Bool, Repr::Int))
                    }
                    _ => Ok((RValue::Use(Operand::Const(Const::Bool(true))), Ty::Bool, Repr::Int)),
                },
            )?;
            let res = self.materialise(rv, Ty::Bool, Repr::Int);
            self.terminate(Term::Return(Some(res)));
            Ok(())
        })();
        let body = std::mem::replace(&mut self.body, Body::new(String::new(), (Ty::Void, Repr::Int)));
        self.swap_in(saved);
        built?;
        Ok(body)
    }

    /// `delete target[key]` where `target` is `Ty::Unknown`, supporting both
    /// string and symbol keys via `DictKey`.
    pub(in crate::build) fn unknown_delete_key(
        &mut self,
        target: Operand,
        key: crate::build::lower::dict::DictKey,
        span: Span,
    ) -> R<Operand> {
        let (rv, _, _) = self.dispatch_dict_key(
            key,
            Ty::Bool,
            Repr::Int,
            span,
            |b, str_key| {
                let deleter = b.unknown_deleter()?;
                Ok((
                    b.user_call(deleter, vec![target.clone(), str_key], Ty::Bool, Repr::Int),
                    Ty::Bool,
                    Repr::Int,
                ))
            },
            |b, sym| {
                let dict_ty = Ty::Dict(Arc::new(Ty::Unknown));
                if let Some((_, rec_tag)) = b.a.slot_of(&Ty::Unknown, &dict_ty) {
                    let out = b.temp(Ty::Bool, Repr::Int);
                    let tag = b.into_temp(RValue::SumTag(target.clone()), Ty::Num, Repr::Int);
                    let is_rec = b.into_temp(
                        RValue::Binary(BinOp::Eq, tag, Operand::Const(Const::Int(i64::from(rec_tag)))),
                        Ty::Bool,
                        Repr::Int,
                    );
                    let (hit, miss, join) = (b.fresh(), b.fresh(), b.fresh());
                    b.terminate(Term::If { cond: is_rec, then: hit, else_: miss });
                    b.start(hit);
                    let d = b.into_temp(b.sum_get(&Ty::Unknown, &dict_ty, target.clone()), dict_ty, Repr::F64);
                    let del = b.rt_call("ts_dict_del_sym", vec![d, sym], Ty::Bool, Repr::Int);
                    b.emit(StmtKind::Assign(Place::Local(out), del));
                    b.terminate(Term::Goto(join));
                    b.start(miss);
                    b.emit(StmtKind::Assign(Place::Local(out), RValue::Use(Operand::Const(Const::Bool(true)))));
                    b.terminate(Term::Goto(join));
                    b.start(join);
                    return Ok((RValue::Use(Operand::Copy(Place::Local(out))), Ty::Bool, Repr::Int));
                }
                Ok((RValue::Use(Operand::Const(Const::Bool(true))), Ty::Bool, Repr::Int))
            },
        )?;
        Ok(self.materialise(rv, Ty::Bool, Repr::Int))
    }
}
