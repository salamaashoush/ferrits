//! `JSON.stringify`, written as a flat sequence of appends.
//!
//! The layout is known here, so there is no document to build first and no
//! dispatch per value: the walk is emitted where the call is.

use super::super::*;
use super::Cx;

impl<'a> Builder<'a> {
    /// `JSON.stringify(value, null, space)`, as the walk over the value's type.
    ///
    /// The writer is the only thing the runtime holds. Everything about what
    /// goes into it is decided here, where the layout is known, which is the
    /// whole of what the type information buys: a field name is a constant, an
    /// order is the layout's, and nothing at run time asks a value what it is.
    pub(in crate::build) fn json_stringify(
        &mut self,
        c: &'a CallExpression<'a>,
        span: Span,
    ) -> R<(RValue, Ty, Repr)> {
        let Some(e) = c.arguments.first().and_then(|a| a.as_expression()) else {
            return err(self.file, span, "`JSON.stringify` needs a value");
        };
        let (rv, vty, vrepr) = self.expr(e)?;
        let v = self.materialise(rv, vty.clone(), vrepr);
        // The spacing, which is a number or a string and goes over as both so
        // the runtime needs no tag for which it was.
        let (num, text) = match c.arguments.get(2).and_then(|a| a.as_expression()) {
            Some(sp) => {
                let (srv, sty, srepr) = self.expr(sp)?;
                let s = self.materialise(srv, sty.clone(), srepr);
                match sty.inner() {
                    Ty::Str | Ty::StrLit(_) | Ty::StrSet(_) => {
                        (Operand::Const(Const::F64(0f64.to_bits())), s)
                    }
                    _ => {
                        let n = self.coerce(s, Ty::Num, srepr, Repr::F64);
                        (n, Operand::Const(Const::Undef))
                    }
                }
            }
            None => (
                Operand::Const(Const::F64(0f64.to_bits())),
                Operand::Const(Const::Undef),
            ),
        };
        // Which of the two strategies the walk uses. Indentation is what makes
        // a separator depend on the run, so a call that cannot indent has one
        // the compiler can write down: see `ts_json_lit_key` in `json.c`. A
        // spacing argument the checker did not settle keeps the dynamic path.
        let compact = match c.arguments.get(2).and_then(|a| a.as_expression()) {
            None => true,
            Some(sp) => matches!(
                self.a.ty.get(&sp.node_id()),
                Some(Ty::Undef | Ty::Null)
            ) || matches!(sp, Expression::NumericLiteral(n) if n.value < 1.0),
        };
        // A value that may be absent at the top answers `undefined` rather
        // than a document, which is the one place the writer's own `null` is
        // the wrong answer: it is a value position everywhere else and this is
        // not one. The checker gives the call `string | undefined` for it, and
        // the two sides meet in a slot.
        let spacing = Spacing { num, text, compact };
        let optional = matches!(&vty, Ty::Opt(_, n) if n.undef && !n.null);
        if optional {
            let out = Ty::Str.opt();
            let slot = self.temp(out.clone(), Repr::F64);
            let nullish = self.json_is_nullish(&v);
            let (gone, here, after) = (self.fresh(), self.fresh(), self.fresh());
            self.terminate(Term::If { cond: nullish, then: gone, else_: here });
            self.start(gone);
            self.emit(StmtKind::Assign(
                Place::Local(slot),
                RValue::Use(Operand::Const(Const::Undef)),
            ));
            self.terminate(Term::Goto(after));
            self.start(here);
            let inner = match &vty {
                Ty::Opt(inner, _) => (**inner).clone(),
                _ => Ty::Str,
            };
            let held = if crate::ty::opt_boxed(&inner) {
                self.into_temp(RValue::Unbox(v.clone(), inner.clone()), inner.clone(), Repr::F64)
            } else {
                v.clone()
            };
            let doc = self.json_document(held, &inner, Repr::F64, &spacing, span)?;
            self.emit(StmtKind::Assign(Place::Local(slot), doc));
            self.terminate(Term::Goto(after));
            self.start(after);
            return Ok((RValue::Use(Operand::Copy(Place::Local(slot))), out, Repr::F64));
        }
        let out = self.json_document(v, &vty, vrepr, &spacing, span)?;
        Ok((out, Ty::Str, Repr::F64))
    }

    /// The document one value writes, which is the whole of what
    /// `JSON.stringify` was before an absent one had to answer nothing.
    fn json_document(
        &mut self,
        v: Operand,
        vty: &Ty,
        vrepr: Repr,
        spacing: &Spacing,
        span: Span,
    ) -> R<RValue> {
        let Spacing { num, text, compact } = spacing.clone();
        let w = self.rt_call("ts_json_begin", vec![num, text], Ty::Undef, Repr::F64);
        let w = self.into_temp(w, Ty::Undef, Repr::F64);
        let outer = std::mem::replace(&mut self.json_compact, compact);
        let written = self.json_write(&w, v, vty, vrepr, span);
        self.json_compact = outer;
        written?;
        Ok(self.rt_call("ts_json_end", vec![w], Ty::Str, Repr::F64))
    }

    /// One value, in whatever shape its type says.
    pub(in crate::build) fn json_write(
        &mut self,
        w: &Operand,
        v: Operand,
        ty: &Ty,
        repr: Repr,
        span: Span,
    ) -> R<()> {
        // Nullish is one answer whichever of the two it is: JSON writes `null`
        // for both in a value position, and the difference only matters for a
        // property, where `undefined` is what makes the name disappear.
        if let Ty::Opt(inner, _) = ty {
            let nullish = self.json_is_nullish(&v);
            let (as_null, as_value, after) = (self.fresh(), self.fresh(), self.fresh());
            self.terminate(Term::If { cond: nullish, then: as_null, else_: as_value });
            self.start(as_null);
            let call = self.rt_call("ts_json_null", vec![w.clone()], Ty::Void, Repr::Int);
            self.emit(StmtKind::Eval(call));
            self.terminate(Term::Goto(after));
            self.start(as_value);
            let inner = (**inner).clone();
            // A number or a boolean under an option is a box rather than the
            // value, so the branch that has one reads through it.
            let held = if !crate::ty::opt_boxed(&inner) {
                v
            } else {
                self.into_temp(RValue::Unbox(v, inner.clone()), inner.clone(), Repr::F64)
            };
            self.json_write(w, held, &inner, Repr::F64, span)?;
            self.terminate(Term::Goto(after));
            self.start(after);
            return Ok(());
        }
        let call = match ty {
            Ty::Num | Ty::NumSet(_) => {
                let d = self.coerce(v, Ty::Num, repr, Repr::F64);
                self.rt_call("ts_json_num", vec![w.clone(), d], Ty::Void, Repr::Int)
            }
            Ty::Bool | Ty::BoolLit(_) => {
                self.rt_call("ts_json_bool", vec![w.clone(), v], Ty::Void, Repr::Int)
            }
            Ty::Str | Ty::StrLit(_) | Ty::StrSet(_) => {
                self.rt_call("ts_json_str", vec![w.clone(), v], Ty::Void, Repr::Int)
            }
            // The text as it stands, which is the whole of what `rawJSON` is
            // for: a number too large for a double keeps its digits because
            // nothing here reads it as one.
            Ty::RawJson => {
                self.rt_call("ts_json_raw", vec![w.clone(), v], Ty::Void, Repr::Int)
            }
            Ty::Null => self.rt_call("ts_json_null", vec![w.clone()], Ty::Void, Repr::Int),
            // Node reaches `Date.prototype.toJSON` for this, which answers the
            // ISO string, and `null` for an instant that is not one. Written
            // here for the reason the `Buffer` form below is: this is where the
            // type is known.
            Ty::Date => {
                self.rt_call("ts_json_date", vec![w.clone(), v], Ty::Void, Repr::Int)
            }
            // An array of scalars goes over whole: the runtime writes the
            // open, every element and the close with one reservation, which is
            // what knowing the element type is worth.
            Ty::Array(elem) => {
                let whole = match elem.as_ref() {
                    Ty::Str | Ty::StrLit(_) | Ty::StrSet(_) => Some("ts_json_arr_str"),
                    Ty::Num | Ty::NumSet(_) => Some(if self.elem_r(elem) == Repr::Int {
                        "ts_json_arr_i64"
                    } else {
                        "ts_json_arr_f64"
                    }),
                    _ => None,
                };
                if let Some(helper) = whole {
                    let call =
                        self.rt_call(helper, vec![w.clone(), v], Ty::Void, Repr::Int);
                    self.emit(StmtKind::Eval(call));
                    return Ok(());
                }
                return self.json_list(w, v, elem, false, span);
            }
            // A `Buffer` writes `{"type":"Buffer","data":[...]}`, which is
            // what node's `Buffer.prototype.toJSON` answers and what
            // `JSON.stringify` reaches through it. It is written here rather
            // than through that member because this is where the type is
            // known, which is where every other decision about a document is
            // made; the member itself needs a record this cannot spell, and
            // `src/api/buffer.rs` says why.
            Ty::TypedArray(crate::ty::Prim::U8B) => {
                let open =
                    self.rt_call("ts_json_obj_open", vec![w.clone()], Ty::Void, Repr::Int);
                self.emit(StmtKind::Eval(open));
                let key = Operand::Const(Const::Str(self.intern(&json_quoted("type"))));
                let val = Operand::Const(Const::Str(self.intern("Buffer")));
                let call = self.rt_call(
                    "ts_json_field_str",
                    vec![w.clone(), key, val],
                    Ty::Void,
                    Repr::Int,
                );
                self.emit(StmtKind::Eval(call));
                let key = Operand::Const(Const::Str(self.intern(&json_quoted("data"))));
                let call =
                    self.rt_call("ts_json_key", vec![w.clone(), key], Ty::Void, Repr::Int);
                self.emit(StmtKind::Eval(call));
                self.json_list(w, v, &Ty::Num, false, span)?;
                let close =
                    self.rt_call("ts_json_obj_close", vec![w.clone()], Ty::Void, Repr::Int);
                self.emit(StmtKind::Eval(close));
                return Ok(());
            }
            // An object with the indices as names, which surprises people and
            // is what both engines print.
            Ty::TypedArray(_) => return self.json_list(w, v, &Ty::Num, true, span),
            Ty::Tuple(items) => {
                let items = items.clone();
                let Some(&shape) = self.a.tuple_shape.get(items.as_slice()) else {
                    return err(self.file, span, "this tuple type has no layout");
                };
                let Some(base) = v.local() else {
                    return err(self.file, span, "writing this tuple is not supported yet in the MIR builder");
                };
                let open =
                    self.rt_call("ts_json_arr_open", vec![w.clone()], Ty::Void, Repr::Int);
                self.emit(StmtKind::Eval(open));
                for (i, it) in items.iter().enumerate() {
                    let load = RValue::Load(Place::Field {
                        base,
                        index: i as u32,
                        owner: FieldOwner::Tuple(shape),
                    });
                    let f = self.borrow_temp(load, it.clone(), Repr::F64, base);
                    self.json_write(w, f, it, Repr::F64, span)?;
                }
                self.rt_call("ts_json_arr_close", vec![w.clone()], Ty::Void, Repr::Int)
            }
            // The order is the one the literal was written in rather than the
            // one the layout holds. Those differ because a layout is shared
            // between every spelling of the same fields, and JSON key order is
            // observable, so `sh.keys` is what this reads and a layout written
            // two ways is refused by name.
            Ty::Shape(idx) => {
                let Some(sh) = self.a.shapes.get(*idx as usize).cloned() else {
                    return err(self.file, span, "unknown object layout");
                };
                let Some(base) = v.local() else {
                    return err(self.file, span, "writing this object is not supported yet in the MIR builder");
                };
                let open =
                    self.rt_call("ts_json_obj_open", vec![w.clone()], Ty::Void, Repr::Int);
                self.emit(StmtKind::Eval(open));
                // A property can say what it owes in front of its name only
                // while every property before it is certain to have been
                // written. The first optional one ends that, because whether
                // the next is the first in the object then depends on the run.
                let mut lead = self.json_compact.then_some("");
                for name in json_key_order(&sh) {
                    let Some(i) = sh.fields.iter().position(|f| f.name == name) else { continue };
                    let f = sh.fields[i].clone();
                    let skips = f.ty.nullish().is_some_and(|n| n.undef);
                    self.json_field(w, base, i as u32, FieldOwner::Shape(*idx), &f, lead, span)?;
                    lead = if skips { None } else { lead.map(|_| ",") };
                }
                self.rt_call("ts_json_obj_close", vec![w.clone()], Ty::Void, Repr::Int)
            }
            // An `unknown` is the one type this cannot write out here: two of
            // its six shapes are made of it, so the switch would have no end.
            // The runtime walks it instead, over the same explicit stack the
            // reader uses, which is what lets a document go back out as deep
            // as it came in.
            // The cell a recursive alias settles on goes here too: it is
            // `unknown`'s six shapes under `unknown`'s own tags, so the loop
            // with the explicit stack walks it unchanged. What it is not is
            // `unknown`, and the described box is the whole of the difference.
            Ty::Unknown => {
                let call = self.rt_call("ts_json_unknown", vec![w.clone(), v], Ty::Void, Repr::Int);
                self.emit(StmtKind::Eval(call));
                return Ok(());
            }
            Ty::Sum(i) if self.a.cell_sum == Some(*i) => {
                let call = self.rt_call("ts_json_unknown", vec![w.clone(), v], Ty::Void, Repr::Int);
                self.emit(StmtKind::Eval(call));
                return Ok(());
            }
            // A tagged value is whichever of its shapes the tag says, so this
            // is a switch and one arm per shape.
            Ty::Sum(_) => {
                let of = ty.clone();
                let members = self.a.tagged_members(&of).unwrap_or_default();
                // `undefined` is the null pointer, and the standard drops a
                // property whose value is one. Nothing here can drop the key
                // that was already written, so it writes `null`, which is what
                // `JSON.stringify` does for an array element too.
                let tag = self.into_temp(RValue::SumTag(v.clone()), Ty::Num, Repr::Int);
                let join = self.fresh();
                let mut arms: Vec<(Const, BlockId)> = Vec::new();
                let mut plan: Vec<(BlockId, Ty)> = Vec::new();
                for m in &members {
                    let Some((_, t)) = self.a.slot_of(&of, m) else { continue };
                    let b = self.fresh();
                    arms.push((Const::Int(i64::from(t)), b));
                    plan.push((b, m.clone()));
                }
                let default = self.fresh();
                self.terminate(Term::Switch { scrutinee: tag, arms, default });
                for (b, m) in plan {
                    self.start(b);
                    if m == Ty::Null {
                        let call =
                            self.rt_call("ts_json_null", vec![w.clone()], Ty::Void, Repr::Int);
                        self.emit(StmtKind::Eval(call));
                    } else {
                        // A member comes out of the cell in the form it went
                        // in, and a `number` goes in as a double.
                        let mr = Repr::F64;
                        let inner = self.into_temp(
                            self.sum_get(&of, &m, v.clone()),
                            m.clone(),
                            mr,
                        );
                        self.json_write(w, inner, &m, mr, span)?;
                    }
                    self.terminate(Term::Goto(join));
                }
                self.start(default);
                let call = self.rt_call("ts_json_null", vec![w.clone()], Ty::Void, Repr::Int);
                self.emit(StmtKind::Eval(call));
                self.terminate(Term::Goto(join));
                self.start(join);
                return Ok(());
            }
            // A record's keys are only known at run time, so this walks the
            // table's snapshots rather than a layout. Every entry writes its
            // comma in front of its name, which is what the loop can say and a
            // layout's optional field cannot.
            Ty::Dict(vt) => {
                let vt = (**vt).clone();
                let open =
                    self.rt_call("ts_json_obj_open", vec![w.clone()], Ty::Void, Repr::Int);
                self.emit(StmtKind::Eval(open));
                let ka = self.json_snapshot(v.clone(), "ts_map_keys", &Ty::Str, span)?;
                let va = self.json_snapshot(v, "ts_map_values", &vt, span)?;
                let vr = self.a.elem_repr(&vt);
                let len = self.into_temp(
                    RValue::Len(Operand::Copy(Place::Local(ka))),
                    Ty::Num,
                    Repr::Int,
                );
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
                let cond = self.into_temp(
                    RValue::Binary(BinOp::Lt, Operand::Copy(Place::Local(idx)), len),
                    Ty::Bool,
                    Repr::Int,
                );
                self.terminate(Term::If { cond, then: body_b, else_: exit });
                self.start(body_b);
                let kv = self.into_temp(
                    RValue::Load(Place::Index {
                        base: ka,
                        index: Box::new(Operand::Copy(Place::Local(idx))),
                    }),
                    Ty::Str,
                    Repr::F64,
                );
                let call =
                    self.rt_call("ts_json_key_str", vec![w.clone(), kv], Ty::Void, Repr::Int);
                self.emit(StmtKind::Eval(call));
                let vv = self.into_temp(
                    RValue::Load(Place::Index {
                        base: va,
                        index: Box::new(Operand::Copy(Place::Local(idx))),
                    }),
                    vt.clone(),
                    vr,
                );
                self.json_write(w, vv, &vt, vr, span)?;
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
                self.rt_call("ts_json_obj_close", vec![w.clone()], Ty::Void, Repr::Int)
            }
            // A class declares its properties once and in one order, and a
            // base's come first because that is the order the constructors
            // assign them in. A `#private` field is not a property, so nothing
            // writes it.
            Ty::Class(cname) => {
                let Some(ci) = self.a.classes.get(cname).cloned() else {
                    return err(self.file, span, format!("unknown class `{cname}`"));
                };
                let Some(base) = v.local() else {
                    return err(self.file, span, "writing this object is not supported yet in the MIR builder");
                };
                let open =
                    self.rt_call("ts_json_obj_open", vec![w.clone()], Ty::Void, Repr::Int);
                self.emit(StmtKind::Eval(open));
                let mut lead = self.json_compact.then_some("");
                for (i, f) in ci.fields.iter().enumerate() {
                    if f.name.starts_with('#') {
                        continue;
                    }
                    let f = f.clone();
                    let skips = f.ty.nullish().is_some_and(|n| n.undef);
                    self.json_field(
                        w,
                        base,
                        i as u32,
                        FieldOwner::Class(cname.clone()),
                        &f,
                        lead,
                        span,
                    )?;
                    lead = if skips { None } else { lead.map(|_| ",") };
                }
                self.rt_call("ts_json_obj_close", vec![w.clone()], Ty::Void, Repr::Int)
            }
            other => {
                return err(
                    self.file,
                    span,
                    format!("writing a {other} as JSON is not supported yet in the MIR builder"),
                )
            }
        };
        self.emit(StmtKind::Eval(call));
        Ok(())
    }

    /// A value the walk only reads.
    ///
    /// Nothing in the walk keeps a reference past the call it hands one to,
    /// and nothing in it can mutate the object a value came out of: the calls
    /// are all `ts_json_*` and a replacer, which is the only way a program's
    /// own code could run in the middle, is refused. So counting these is an
    /// increment and a release per value that buys nothing, and on a list of
    /// rows it was four of them per row.
    ///
    /// `rc.rs` elides the same thing for a straight run with no call in it,
    /// which this is the opposite of. What makes it sound here is that the
    /// walk is emitted rather than written: the container is a local that
    /// outlives every use of what came out of it, and this is the code that
    /// knows so.
    pub(in crate::build) fn borrow_temp(&mut self, rv: RValue, ty: Ty, repr: Repr, from: LocalId) -> Operand {
        let o = self.into_temp(rv, ty, repr);
        if let Some(l) = o.local() {
            self.body.locals[l as usize].borrowed = true;
            self.body.locals[l as usize].borrows = Some(from);
        }
        o
    }

    /// Whether a value is `null` or `undefined`, which JSON does not tell
    /// apart in a value position.
    fn json_is_nullish(&mut self, v: &Operand) -> Operand {
        let a = self.into_temp(
            RValue::Binary(BinOp::Eq, v.clone(), Operand::Const(Const::Undef)),
            Ty::Bool,
            Repr::Int,
        );
        let b = self.into_temp(
            RValue::Binary(BinOp::Eq, v.clone(), Operand::Const(Const::Null)),
            Ty::Bool,
            Repr::Int,
        );
        self.into_temp(RValue::Binary(BinOp::BitOr, a, b), Ty::Bool, Repr::Int)
    }

    /// One property of a layout. A field holding `undefined` takes its name
    /// with it, which is the one place the two nullish values differ.
    fn json_field(
        &mut self,
        w: &Operand,
        base: LocalId,
        index: u32,
        owner: FieldOwner,
        f: &crate::infer::Field,
        // What this property owes in front of its name, where that is known
        // here: `None` leaves the writer to work it out. An optional field
        // that might not be written is what makes the fields after it unable
        // to say whether they are the first, so they go back to asking.
        lead: Option<&str>,
        span: Span,
    ) -> R<()> {
        let load = RValue::Load(Place::Field { base, index, owner });
        let v = self.borrow_temp(load, f.ty.clone(), f.repr, base);
        let skips = f.ty.nullish().is_some_and(|n| n.undef);
        let after = if skips {
            let missing = self.into_temp(
                RValue::Binary(BinOp::Eq, v.clone(), Operand::Const(Const::Undef)),
                Ty::Bool,
                Repr::Int,
            );
            let (skip, write) = (self.fresh(), self.fresh());
            self.terminate(Term::If { cond: missing, then: skip, else_: write });
            self.start(write);
            Some(skip)
        } else {
            None
        };
        // Quoted and escaped here rather than at run time. A layout's names
        // are constants the compiler wrote, so the escape scan over `"id"` on
        // every object of every document is work that never has to happen.
        //
        // Where the separator is known too, the whole of the punctuation is
        // one literal and the writer decides nothing about it.
        let name = match lead {
            Some(sep) => self.intern(&format!("{sep}{}:", json_quoted(&f.name))),
            None => self.intern(&json_quoted(&f.name)),
        };
        let key = Operand::Const(Const::Str(name));
        // A name and a scalar go over together. That is most of a document and
        // it is the one thing the runtime cannot work out for itself: it sees
        // one call where it used to see two, each computing a separator and
        // reserving room for one property.
        let flat = lead.is_some();
        let together = match &f.ty {
            Ty::Num | Ty::NumSet(_) => {
                Some(if flat { "ts_json_lit_num" } else { "ts_json_field_num" })
            }
            Ty::Bool | Ty::BoolLit(_) => {
                Some(if flat { "ts_json_lit_bool" } else { "ts_json_field_bool" })
            }
            Ty::Str | Ty::StrLit(_) | Ty::StrSet(_) => {
                Some(if flat { "ts_json_lit_str" } else { "ts_json_field_str" })
            }
            _ => None,
        };
        if let Some(helper) = together {
            let value = if f.ty.is_num() {
                self.coerce(v, Ty::Num, f.repr, Repr::F64)
            } else {
                v
            };
            let call = self.rt_call(helper, vec![w.clone(), key, value], Ty::Void, Repr::Int);
            self.emit(StmtKind::Eval(call));
        } else {
            let helper = if flat { "ts_json_lit_key" } else { "ts_json_key" };
            let call = self.rt_call(helper, vec![w.clone(), key], Ty::Void, Repr::Int);
            self.emit(StmtKind::Eval(call));
            self.json_write(w, v, &f.ty, f.repr, span)?;
        }
        if let Some(skip) = after {
            self.terminate(Term::Goto(skip));
            self.start(skip);
        }
        Ok(())
    }

    /// One of the dense snapshots a record's table keeps, as an array to walk.
    fn json_snapshot(
        &mut self,
        recv: Operand,
        helper: &'static str,
        elem: &Ty,
        span: Span,
    ) -> R<LocalId> {
        let arr = Ty::Array(Box::new(elem.clone()));
        self.runtime_array(elem, "JSON.stringify", span)?;
        let rv = self.rt_call(helper, vec![recv], arr.clone(), Repr::F64);
        let o = self.into_temp(rv, arr, Repr::F64);
        match o.local() {
            Some(l) => Ok(l),
            None => err(self.file, span, "writing this record as JSON is not supported yet"),
        }
    }

    /// Every element of an array, as a list or as an object keyed by index.
    fn json_list(
        &mut self,
        w: &Operand,
        v: Operand,
        elem: &Ty,
        keyed: bool,
        span: Span,
    ) -> R<()> {
        let Some(base) = v.local() else {
            return err(self.file, span, "writing this array is not supported yet in the MIR builder");
        };
        let open = if keyed { "ts_json_obj_open" } else { "ts_json_arr_open" };
        let call = self.rt_call(open, vec![w.clone()], Ty::Void, Repr::Int);
        self.emit(StmtKind::Eval(call));

        let len = self.into_temp(RValue::Len(v), Ty::Num, Repr::Int);
        let idx = self.body.new_temp(Ty::Num, Repr::Int);
        self.emit(StmtKind::Assign(
            Place::Local(idx),
            RValue::Use(Operand::Const(Const::Int(0))),
        ));
        let (head, body_b, exit) = (self.fresh(), self.fresh(), self.fresh());
        self.terminate(Term::Goto(head));
        self.start(head);
        let more = self.into_temp(
            RValue::Binary(BinOp::Lt, Operand::Copy(Place::Local(idx)), len),
            Ty::Bool,
            Repr::Int,
        );
        self.terminate(Term::If { cond: more, then: body_b, else_: exit });
        self.start(body_b);
        if keyed {
            let at = self.coerce(
                Operand::Copy(Place::Local(idx)),
                Ty::Num,
                Repr::Int,
                Repr::F64,
            );
            let key = self.rt_call("ts_json_index", vec![w.clone(), at], Ty::Void, Repr::Int);
            self.emit(StmtKind::Eval(key));
        }
        let er = self.elem_r(elem);
        let load = RValue::Load(Place::Index {
            base,
            index: Box::new(Operand::Copy(Place::Local(idx))),
        });
        let item = self.borrow_temp(load, elem.clone(), er, base);
        self.json_write(w, item, elem, er, span)?;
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
        let close = if keyed { "ts_json_obj_close" } else { "ts_json_arr_close" };
        let call = self.rt_call(close, vec![w.clone()], Ty::Void, Repr::Int);
        self.emit(StmtKind::Eval(call));
        Ok(())
    }
}

pub fn stringify<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    b.json_stringify(cx.call, cx.span)
}

/// `JSON.parse(text)`.
///
/// One call, and the type is the whole of what makes it one: an `unknown` is a
/// tagged pointer, so the reader builds the document into the same
/// representation the compiler emits for a sum and nothing translates between
/// them afterwards.
///
/// The reviver is declared and not built. It is a function called for every
/// name and every value in the document with `this` bound to the holder, which
/// is a walk back over the tree with a dynamic call in it; answering it wrongly
/// would be a divergence, so a program that writes one is told which argument
/// is missing rather than having it ignored.
/// `JSON.isRawJSON(x)`.
///
/// The brand is the type, so for everything the checker can name this folds:
/// a `RawJSON` is one and nothing else is. An `unknown` is the one shape that
/// cannot be answered here, the value having crossed a boundary, and there the
/// described box carries the id that says which type went in.
pub fn is_raw<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let Some(e) = cx.call.arguments.first().and_then(|a| a.as_expression()) else {
        return Ok((RValue::Use(Operand::Const(Const::Bool(false))), Ty::Bool, Repr::Int));
    };
    let (rv, at, r) = b.expr(e)?;
    let v = b.materialise(rv, at.clone(), r);
    if at.inner() == &Ty::Unknown {
        let tag = b.desc_tag(&Ty::Unknown);
        let ask = crate::mir::DescAsk::Builtin(Ty::RawJson);
        return Ok((RValue::DescIs { value: v, ask, tag }, Ty::Bool, Repr::Int));
    }
    let answer = at.inner() == &Ty::RawJson;
    Ok((RValue::Use(Operand::Const(Const::Bool(answer))), Ty::Bool, Repr::Int))
}

pub fn parse<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    if let Some(second) = cx.call.arguments.get(1) {
        return err(
            b.file,
            second.span(),
            "`JSON.parse`'s reviver is not implemented; parse and walk the result instead",
        );
    }
    let Some(e) = cx.call.arguments.first().and_then(|a| a.as_expression()) else {
        return err(b.file, cx.span, "`JSON.parse` needs a document");
    };
    let (rv, ty, repr) = b.expr(e)?;
    let text = b.materialise(rv, ty, repr);
    Ok((b.rt_call("ts_json_parse", vec![text], Ty::Unknown, Repr::F64), Ty::Unknown, Repr::F64))
}

/// What `JSON.stringify`'s third argument settled: the two the runtime takes
/// and whether the walk may use the compact separators.
///
/// One value rather than three arguments because the writer is now called
/// twice, once on each side of the branch an absent value takes.
#[derive(Clone)]
struct Spacing {
    num: Operand,
    text: Operand,
    compact: bool,
}
