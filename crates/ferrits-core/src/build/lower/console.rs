//! `console` and the `util.inspect` behind it: what node prints for a value, and
//! the format specifiers that change it.

use std::sync::Arc;
use super::super::*;
use super::{Args, Cx, Passed};

// An argument to a console line, evaluated: one value, or a spread written
// out in its place a value an element, a tuple's known here and an array's a
// loop.
enum Logged {
    One(Operand, Ty, Repr),
    Tuple(Operand, crate::ty::TupleTy),
    Each(Operand, Ty),
}

// Whether a value of this type may be a string when it runs, which is what
// makes it a format string where it comes first.
fn may_be_string(ty: &Ty) -> bool {
    match ty.inner() {
        Ty::Str | Ty::StrLit(_) | Ty::StrSet(_) | Ty::Unknown | Ty::Any => true,
        Ty::Array(e) => may_be_string(e),
        Ty::Tuple(items) => items.iter().next().is_some_and(may_be_string),
        _ => false,
    }
}

impl<'a> Builder<'a> {
    fn console_log(&mut self, c: &'a CallExpression<'a>, to_err: bool) -> R<(RValue, Ty, Repr)> {
        self.console_log_args(&c.arguments, c.span, to_err)
    }

    fn console_log_args(
        &mut self,
        arguments: &'a [Argument<'a>],
        span: Span,
        to_err: bool,
    ) -> R<(RValue, Ty, Repr)> {
        let begin = if to_err { "ts_err_begin" } else { "ts_log_begin" };
        let end = if to_err { "ts_err_end" } else { "ts_log_end" };

        // A literal first argument holding placeholders is a format string, and
        // the plan for it is made here rather than at run time, where the count
        // of the arguments after it is known here too.
        let spread = arguments.iter().any(|a| matches!(a, Argument::SpreadElement(_)));
        let plan = match arguments.first().and_then(|a| a.as_expression()) {
            Some(Expression::StringLiteral(sl)) if !spread => {
                Self::format_plan(sl.value.as_str(), arguments.len() - 1)
            }
            _ => None,
        };
        if let Some((pieces, used)) = plan {
            return self.console_format_args(arguments, span, to_err, &pieces, used);
        }
        // A format that is not a literal, or one whose arguments arrive
        // through a spread, is scanned while the program runs.
        let first_may_format = match arguments.first() {
            Some(Argument::SpreadElement(sp)) => may_be_string(&self.node_ty(sp.argument.node_id())),
            Some(a) => match a.as_expression() {
                Some(Expression::StringLiteral(sl)) => spread && sl.value.contains('%'),
                Some(e) => arguments.len() > 1 && may_be_string(&self.node_ty(e.node_id())),
                None => false,
            },
            None => false,
        };
        if first_may_format {
            return self.console_dynamic_args(arguments, span, to_err);
        }

        // Every argument is evaluated before the line is opened. That is the
        // order JavaScript uses, and it is what keeps a console.log inside an
        // argument from printing in the middle of this one.
        let values = self.logged_values_args(arguments, span)?;
        let rv = self.rt_call(begin, vec![], Ty::Void, Repr::Int);
        self.emit(StmtKind::Eval(rv));
        for value in values {
            self.logged_each(value, |b, o, t, r| b.log_one(o, &t, r))?;
        }
        let rv = self.rt_call(end, vec![], Ty::Void, Repr::Int);
        self.emit(StmtKind::Eval(rv));
        Ok((RValue::Use(Operand::Const(Const::Undef)), Ty::Void, Repr::Int))
    }

    /// Each value of an argument, in order.
    fn logged_each(&mut self, value: Logged, mut write: impl FnMut(&mut Self, Operand, Ty, Repr) -> R<()>) -> R<()> {
        match value {
            Logged::One(o, t, r) => write(self, o, t, r),
            Logged::Tuple(o, items) => self.walk_tuple(&o, &items, |b, _, ty, load| {
                let v = b.into_temp(load, ty.clone(), Repr::F64);
                write(b, v, ty.clone(), Repr::F64)
            }),
            Logged::Each(o, elem) => {
                let repr = self.elem_r(&elem);
                let base = o.local().expect("a spread array is materialised");
                self.each_index(&o, |b, index| {
                    let load = RValue::Load(Place::Index { base, index: Box::new(index) });
                    let v = b.into_temp(load, elem.clone(), repr);
                    write(b, v, elem.clone(), repr)
                })
            }
        }
    }

    /// A console line whose format the compiler could not plan: a string the
    /// program built, or arguments arriving through a spread. The runtime scans
    /// the format as node does and answers the placeholder each argument meets;
    /// the conversion for each is still chosen here, from the argument's type.
    fn console_dynamic_args(
        &mut self,
        arguments: &'a [Argument<'a>],
        span: Span,
        to_err: bool,
    ) -> R<(RValue, Ty, Repr)> {
        let values = self.logged_values_args(arguments, span)?;
        self.console_dynamic_logged(values, to_err)
    }

    fn console_dynamic_logged(
        &mut self,
        values: Vec<Logged>,
        to_err: bool,
    ) -> R<(RValue, Ty, Repr)> {
        let begin = if to_err { "ts_err_begin" } else { "ts_log_begin" };
        let end = if to_err { "ts_err_end" } else { "ts_log_end" };
        let rv = self.rt_call(begin, vec![], Ty::Void, Repr::Int);
        self.emit(StmtKind::Eval(rv));
        let mut total = Operand::Const(Const::Int(0));
        for value in &values {
            let count = match value {
                Logged::One(..) => Operand::Const(Const::Int(1)),
                Logged::Tuple(o, items) => self.tuple_length(o, items),
                Logged::Each(o, _) => self.into_temp(RValue::Len(o.clone()), Ty::Num, Repr::Int),
            };
            total = self.into_temp(RValue::Binary(BinOp::Add, total, count), Ty::Num, Repr::Int);
        }
        let total = self.into_temp(RValue::Cast { op: CastOp::IntToF64, val: total }, Ty::Num, Repr::F64);
        let rv = self.rt_call("ts_fmt_start", vec![total], Ty::Void, Repr::Int);
        self.emit(StmtKind::Eval(rv));
        for value in values {
            self.logged_each(value, |b, o, t, r| b.format_step(o, &t, r))?;
        }
        let rv = self.rt_call("ts_fmt_close", vec![], Ty::Void, Repr::Int);
        self.emit(StmtKind::Eval(rv));
        let rv = self.rt_call(end, vec![], Ty::Void, Repr::Int);
        self.emit(StmtKind::Eval(rv));
        Ok((RValue::Use(Operand::Const(Const::Undef)), Ty::Void, Repr::Int))
    }

    /// One argument of a line the runtime is formatting: the placeholder it
    /// meets, and the conversion that placeholder asks of its type. A string
    /// hands itself over in case it is the format; an `unknown` does where it
    /// holds one.
    fn format_step(&mut self, o: Operand, ty: &Ty, repr: Repr) -> R<()> {
        let kind = self.temp(Ty::Num, Repr::F64);
        if matches!(ty.inner(), Ty::Str | Ty::StrLit(_) | Ty::StrSet(_)) && !ty.is_opt() {
            let rv = self.rt_call("ts_fmt_next_str", vec![o.clone()], Ty::Num, Repr::F64);
            self.emit(StmtKind::Assign(Place::Local(kind), rv));
        } else if matches!(ty.inner(), Ty::Unknown | Ty::Any) && !ty.is_opt()
            && let Some(is_str) = self.narrow_test(&o, &Ty::Unknown, &Ty::Str)
        {
            let (yes, no, join) = (self.fresh(), self.fresh(), self.fresh());
            self.terminate(Term::If { cond: is_str, then: yes, else_: no });
            self.start(yes);
            let text = self.tagged_member_read(&Ty::Unknown, &Ty::Str, o.clone(), Repr::F64);
            let rv = self.rt_call("ts_fmt_next_str", vec![text], Ty::Num, Repr::F64);
            self.emit(StmtKind::Assign(Place::Local(kind), rv));
            self.terminate(Term::Goto(join));
            self.start(no);
            let rv = self.rt_call("ts_fmt_next", vec![], Ty::Num, Repr::F64);
            self.emit(StmtKind::Assign(Place::Local(kind), rv));
            self.terminate(Term::Goto(join));
            self.start(join);
        } else {
            let rv = self.rt_call("ts_fmt_next", vec![], Ty::Num, Repr::F64);
            self.emit(StmtKind::Assign(Place::Local(kind), rv));
        }
        let code = self.into_temp(
            RValue::Cast { op: CastOp::F64ToInt, val: Operand::Copy(Place::Local(kind)) },
            Ty::Num,
            Repr::Int,
        );
        let writer = self.format_writer(ty, repr)?;
        self.emit(StmtKind::Eval(RValue::Call { func: Callee::Static(writer), args: vec![o, code] }));
        Ok(())
    }

    /// The function writing a value of one type by the placeholder it met:
    /// the format itself where it was the format, the value as a plain
    /// argument where it met none, and each placeholder's conversion else.
    fn format_writer(&mut self, ty: &Ty, repr: Repr) -> R<String> {
        let key = (ty.clone(), repr);
        if let Some(name) = self.format_writers.get(&key) {
            return Ok(name.clone());
        }
        let name = format!("ts.format.write.{}", self.format_writers.len());
        self.format_writers.insert(key, name.clone());
        let saved = self.swap_out();
        self.body = Body::new(name.clone(), (Ty::Void, Repr::Int));
        let value = self.body.new_local(ty.clone(), repr, None);
        self.body.params.push(value);
        let code = self.body.new_local(Ty::Num, Repr::Int, None);
        self.body.params.push(code);
        let entry = self.fresh();
        self.start_entry(entry);
        let built = self.format_writer_body(Operand::Copy(Place::Local(value)), Operand::Copy(Place::Local(code)), ty, repr);
        self.terminate(Term::Return(None));
        let body = std::mem::replace(&mut self.body, Body::new(String::new(), (Ty::Void, Repr::Int)));
        self.swap_in(saved);
        built?;
        self.extra.push(body);
        Ok(name)
    }

    fn format_writer_body(&mut self, o: Operand, code: Operand, ty: &Ty, repr: Repr) -> R<()> {
        const KINDS: [(u8, FmtKind); 8] = [
            (b's', FmtKind::Str), (b'd', FmtKind::Num), (b'i', FmtKind::Int), (b'f', FmtKind::Float),
            (b'j', FmtKind::Json), (b'o', FmtKind::InspectHidden), (b'O', FmtKind::Inspect), (b'c', FmtKind::Css),
        ];
        let done = self.fresh();
        let format = self.fresh();
        let plain = self.fresh();
        let blocks: Vec<BlockId> = KINDS.iter().map(|_| self.fresh()).collect();
        let mut arms: Vec<(Const, BlockId)> = vec![(Const::Int(-1), format)];
        arms.extend(KINDS.iter().zip(&blocks).map(|((letter, _), b)| (Const::Int(i64::from(*letter)), *b)));
        self.terminate(Term::Switch { scrutinee: code, arms, default: plain });
        self.start(format);
        self.terminate(Term::Goto(done));
        for ((_, placeholder), block) in KINDS.iter().zip(blocks) {
            self.start(block);
            self.log_formatted(o.clone(), ty, repr, placeholder)?;
            self.terminate(Term::Goto(done));
        }
        self.start(plain);
        self.log_one(o, ty, repr)?;
        self.terminate(Term::Goto(done));
        self.start(done);
        Ok(())
    }

    /// Every argument evaluated before the line is opened. That is the order
    /// JavaScript uses, and it is what keeps a console.log inside an argument
    /// from printing in the middle of this one.
    fn logged_values(&mut self, c: &'a CallExpression<'a>) -> R<Vec<Logged>> {
        self.logged_values_args(&c.arguments, c.span)
    }

    fn logged_values_args(&mut self, arguments: &'a [Argument<'a>], span: Span) -> R<Vec<Logged>> {
        let mut values = Vec::new();
        for (at, arg) in arguments.iter().enumerate() {
            let later = self.rest_impure(arguments[at + 1..].iter().map(|a| a.as_expression()));
            if let Argument::SpreadElement(spread) = arg {
                let (o, t, _) = self.spread_source(spread)?;
                values.push(match t.inner().clone() {
                    Ty::Tuple(items) => Logged::Tuple(o, items),
                    Ty::Array(elem) => Logged::Each(o, Arc::unwrap_or_clone(elem)),
                    other => {
                        return err(self.file, spread.span, format!("a spread of `{other}` is not an array or a tuple"));
                    }
                });
                continue;
            }
            let Some(e) = arg.as_expression() else {
                return err(self.file, span, "this argument is not supported yet in the MIR builder");
            };
            let (rv, t, r) = self.expr(e)?;
            let o = self.materialise(rv, t.clone(), r);
            let o = self.snapshot(o, &t, r, later);
            values.push(Logged::One(o, t, r));
        }
        Ok(values)
    }


    /// Print one value by what it is. An option is a branch: undefined and
    /// null print as themselves, and anything else is read out of the option
    /// first, which for a number means reading the box.
    fn log_one(&mut self, o: Operand, ty: &Ty, repr: Repr) -> R<()> {
        if *ty == Ty::Any { return self.log_one(o, &Ty::Unknown, repr); }
        // `void` prints as `undefined`, which is what it is at run time: the
        // result of a call that answers nothing is the same value node prints
        // for it. `console.log(f())` over a `void` function was refused where
        // node prints `undefined` and tsc accepts the call.
        if *ty == Ty::Void {
            return self.log_word("undefined");
        }
        if matches!(ty.inner(), Ty::Null | Ty::Undef) {
            let text = self.nullish_word(o, "null");
            return self.log_one(text, &Ty::Str, Repr::F64);
        }
        if let Ty::Opt(inner, n) = ty {
            let inner = (**inner).clone();
            let done = self.fresh();
            let present = self.fresh();

            if n.undef {
                let is_undef = self.into_temp(
                    RValue::Binary(BinOp::Eq, o.clone(), Operand::Const(Const::Undef)),
                    Ty::Bool,
                    Repr::Int,
                );
                let undef_b = self.fresh();
                let next = self.fresh();
                self.terminate(Term::If { cond: is_undef, then: undef_b, else_: next });
                self.start(undef_b);
                self.log_word("undefined")?;
                self.terminate(Term::Goto(done));
                self.start(next);
            }
            if n.null {
                let is_null = self.into_temp(
                    RValue::Binary(BinOp::Eq, o.clone(), Operand::Const(Const::Null)),
                    Ty::Bool,
                    Repr::Int,
                );
                let null_b = self.fresh();
                self.terminate(Term::If { cond: is_null, then: null_b, else_: present });
                self.start(null_b);
                self.log_word("null")?;
                self.terminate(Term::Goto(done));
            } else {
                self.terminate(Term::Goto(present));
            }

            self.start(present);
            let (urv, ut, ur) =
                self.convert(RValue::Use(o), ty.clone(), repr, &inner, Repr::F64);
            let uo = self.materialise(urv, ut.clone(), ur);
            self.log_one(uo, &ut, ur)?;
            self.terminate(Term::Goto(done));

            self.start(done);
            return Ok(());
        }
        // A tagged value is whichever shape the tag says, and each is printed
        // the way it would be on its own: a string here is at the top level
        // and is written raw, where the same string inside a container is
        // quoted.
        if matches!(ty, Ty::Sum(_) | Ty::Unknown) {
            let of = ty.clone();
            let members = self.a.tagged_members(&of).unwrap_or_default();
            // Nothing at all is the null pointer, and `null` is the singleton
            // whose low bits are the same tag zero. The two have to be told
            // apart before the switch, which cannot.
            let done = self.fresh();
            let absent = self.into_temp(
                RValue::Binary(BinOp::Eq, o.clone(), Operand::Const(Const::Undef)),
                Ty::Bool,
                Repr::Int,
            );
            let gone = self.fresh();
            let here = self.fresh();
            self.terminate(Term::If { cond: absent, then: gone, else_: here });
            self.start(gone);
            self.log_word("undefined")?;
            self.terminate(Term::Goto(done));
            self.start(here);
            let tag = self.into_temp(RValue::SumTag(o.clone()), Ty::Num, Repr::Int);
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
                if m == Ty::Described {
                    self.inspect_described(o.clone(), &of, false)?;
                    self.terminate(Term::Goto(join));
                    continue;
                }
                // The same as the one inside a container: the cell holds all
                // sixty-four bits whatever representation a `number` has
                // elsewhere in the program.
                let mr = Repr::F64;
                let inner = self.tagged_member_read(&of, &m, o.clone(), mr);
                self.log_one(inner, &m, mr)?;
                self.terminate(Term::Goto(join));
            }
            self.start(default);
            self.log_word("undefined")?;
            self.terminate(Term::Goto(join));
            self.start(join);
            self.terminate(Term::Goto(done));
            self.start(done);
            return Ok(());
        }
        // A composite goes through the formatter, which measures the widths
        // and decides the line breaks, and comes back as one string. A string
        // at the top level is written raw; the same string inside a container
        // is quoted, which is the one place the two disagree.
        if !Self::is_scalar_log(ty) {
            self.ins_one(o, ty, repr)?;
            let built = self.rt_call("ts_ins_take", vec![], Ty::Str, Repr::F64);
            let sv = self.materialise(built, Ty::Str, Repr::F64);
            let rv = self.rt_call("ts_log_str", vec![sv], Ty::Void, Repr::Int);
            self.emit(StmtKind::Eval(rv));
            return Ok(());
        }
        let helper: &'static str = match (ty, repr) {
            (Ty::Str | Ty::StrLit(_) | Ty::StrSet(_), _) => "ts_log_str",
            (Ty::Bool | Ty::BoolLit(_), _) => "ts_log_bool",
            (Ty::Num | Ty::NumSet(_), Repr::Int) => "ts_log_int",
            (Ty::Num | Ty::NumSet(_), Repr::F64) => "ts_log_num",
            _ => "ts_log_str",
        };
        let rv = self.rt_call(helper, vec![o], Ty::Void, Repr::Int);
        self.emit(StmtKind::Eval(rv));
        Ok(())
    }

    /// Whether `console.log` can print this without a formatter frame.
    fn is_scalar_log(ty: &Ty) -> bool {
        matches!(
            ty.inner(),
            // A literal type is its primitive at run time and prints as one.
            // Narrowing a sum by `typeof` answers the member, so a string
            // literal member reached here as `"x"`, missed every arm and went
            // through the inspector, which quotes: `console.log("s", p)`
            // wrote `s 'x'` where node writes `s x`.
            Ty::Str
                | Ty::StrLit(_)
                | Ty::StrSet(_)
                | Ty::Bool
                | Ty::BoolLit(_)
                | Ty::Num
                | Ty::NumSet(_)
                | Ty::Undef
                | Ty::Null
        )
    }

    /// The `util.inspect` walk, emitted from the static type.
    ///
    /// node discovers a value's shape as it goes and counts depth at run time;
    /// here the shape is known, so the field names are constants. What the
    /// runtime is left with is what nothing static can answer: how deep the
    /// walk is and how wide each rendered child came out.
    /// A layout's properties, in one of the orders its values were made in.
    /// A value made at this layout, in the order `Object.keys` answers,
    /// which is the order the keys were written and not the layout order.
    fn ins_layout(&mut self, o: &Operand, sh: u32) -> R<()> {
        let Some(shape) = self.a.shapes.get(sh as usize).cloned() else {
            return err(self.file, Span::default(), "unknown object layout");
        };
        // What node writes in front of an object made without a prototype,
        // which a `SELECT`'s row is. The layout carries the flag and is
        // interned apart from the one with the same fields, so nothing a
        // program wrote picks this up.
        if shape.null_proto {
            let rv = self.rt_call("ts_ins_null_proto_layout", vec![], Ty::Void, Repr::Int);
            self.emit(StmtKind::Eval(rv));
        }
        let begin = self.rt_call("ts_ins_begin", vec![Operand::Const(Const::Int(0))], Ty::Void, Repr::Int);
        self.emit(StmtKind::Eval(begin));
        let Some(base) = o.local() else {
            return err(self.file, Span::default(), "this object cannot be printed yet");
        };
        let owner = FieldOwner::Shape(sh);
        self.each_key_order(base, sh, |b, entry| match entry {
            Entry::Declared(order, _) => b.inspect_fields(base, sh, &shape, &owner, order),
            // Printed as a record's entry is, the name and its value both
            // data.
            Entry::Other { key, value } => {
                let name = b.rt_call("ts_ins_key", vec![key], Ty::Void, Repr::Int);
                b.emit(StmtKind::Eval(name));
                b.ins_one(value, &Ty::Unknown, Repr::F64)
            }
        })?;
        let end = self.rt_call("ts_ins_end", vec![], Ty::Void, Repr::Int);
        self.emit(StmtKind::Eval(end));
        Ok(())
    }

    fn inspect_fields(
        &mut self,
        base: LocalId,
        sh: u32,
        shape: &crate::infer::Shape,
        owner: &FieldOwner,
        order: &[String],
    ) -> R<()> {
        for name in order {
            let Some((i, f)) = shape.field(name) else { continue };
            // An accessor prints as what it is rather than what it would
            // answer, which is node's way of not running a getter to print.
            if let Some((getter, property)) = crate::infer::accessor_half(name) {
                let other = shape.accessor(!getter, property).is_some();
                if !getter && other {
                    continue;
                }
                let word = match (getter, other) {
                    (true, true) => "[Getter/Setter]",
                    (true, false) => "[Getter]",
                    _ => "[Setter]",
                };
                let (key, word) = (self.intern(property), self.intern(word));
                for (helper, text) in [("ts_ins_key", key), ("ts_ins_word", word)] {
                    let rv = self.rt_call(helper, vec![Operand::Const(Const::Str(text))], Ty::Void, Repr::Int);
                    self.emit(StmtKind::Eval(rv));
                }
                continue;
            }
            let (fty, frepr) = (f.ty.clone(), f.repr);
            // A property the object never had is not printed, which is
            // node's answer and was the visible half of this: an
            // optional property has a slot either way, so a layout
            // that records nothing printed `x: undefined` for one that
            // was never written.
            let join = match self.is_present(base, owner, i as u32) {
                Some(cond) => {
                    let then_b = self.fresh();
                    let after = self.fresh();
                    self.terminate(Term::If { cond, then: then_b, else_: after });
                    self.start(then_b);
                    Some(after)
                }
                None => None,
            };
            let key = self.intern(name);
            let rv = self.rt_call(
                "ts_ins_key",
                vec![Operand::Const(Const::Str(key))],
                Ty::Void,
                Repr::Int,
            );
            self.emit(StmtKind::Eval(rv));
            let fv = self.into_temp(
                RValue::Load(Place::Field {
                    base,
                    index: i as u32,
                    owner: FieldOwner::Shape(sh),
                }),
                fty.clone(),
                frepr,
            );
            self.ins_one(fv, &fty, frepr)?;
            if let Some(after) = join {
                self.terminate(Term::Goto(after));
                self.start(after);
            }
        }
        Ok(())
    }

    pub(in crate::build) fn ins_one(&mut self, o: Operand, ty: &Ty, repr: Repr) -> R<()> {
        self.ins_closing(|b| b.ins_one_walk(o, ty, repr))
    }

    /// Whether the value about to be printed sits past the depth node walks
    /// to, asked of the frames open around it. Asked as the program runs, so
    /// each type's printer is one function whatever depth reaches it, where a
    /// depth known while compiling made a copy of it for every level. Emits
    /// the test and starts the arm past the limit; `ins_within` ends it.
    fn ins_past(&mut self) -> BlockId {
        let deep = self.rt_call("ts_ins_deep", vec![], Ty::Bool, Repr::Int);
        let deep = self.into_temp(deep, Ty::Bool, Repr::Int);
        let (past, within) = (self.fresh(), self.fresh());
        self.terminate(Term::If { cond: deep, then: past, else_: within });
        self.start(past);
        within
    }

    /// The arm past the limit is written: what follows is the walk, which
    /// meets it where the printer returns.
    fn ins_within(&mut self, within: BlockId) {
        let join = self.fresh();
        self.terminate(Term::Goto(join));
        self.start(within);
        self.ins_joins.push(join);
    }

    /// `[Object]` past the limit, the walk within it.
    fn ins_deep_word(&mut self, word: &str) {
        let within = self.ins_past();
        let w = self.intern(word);
        let rv = self.rt_call("ts_ins_word", vec![Operand::Const(Const::Str(w))], Ty::Void, Repr::Int);
        self.emit(StmtKind::Eval(rv));
        self.ins_within(within);
    }

    /// A printer whose limit tests meet their walks where it returns.
    fn ins_closing(&mut self, walk: impl FnOnce(&mut Self) -> R<()>) -> R<()> {
        let mark = self.ins_joins.len();
        let done = walk(self);
        for join in self.ins_joins.split_off(mark).into_iter().rev() {
            if done.is_ok() {
                self.terminate(Term::Goto(join));
                self.start(join);
            }
        }
        done
    }

    fn ins_one_walk(&mut self, o: Operand, ty: &Ty, repr: Repr) -> R<()> {
        if *ty == Ty::Any { return self.ins_one(o, &Ty::Unknown, repr); }
        let composite = matches!(
            ty,
            Ty::Array(_) | Ty::ArrayMin(..) | Ty::OpenTuple(_) | Ty::Tuple(_) | Ty::Map(..) | Ty::Set(_) | Ty::Dict(_)
                | Ty::Union(_) | Ty::Sum(_) | Ty::Indexed { .. } | Ty::Iface(_)
        );
        if composite && repr == Repr::F64 {
            if self.value_inspecting.as_ref() == Some(ty) {
                self.value_inspecting = None;
            } else {
                return self.ins_value_called(o, ty);
            }
        }
        let call0 = |b: &mut Self, name: &'static str| {
            let rv = b.rt_call(name, vec![], Ty::Void, Repr::Int);
            b.emit(StmtKind::Eval(rv));
        };
        let word = |b: &mut Self, w: &str| {
            let i = b.intern(w);
            let rv = b.rt_call(
                "ts_ins_word",
                vec![Operand::Const(Const::Str(i))],
                Ty::Void,
                Repr::Int,
            );
            b.emit(StmtKind::Eval(rv));
        };

        if *ty == Ty::Void {
            word(self, "undefined");
            return Ok(());
        }
        if matches!(ty.inner(), Ty::Null | Ty::Undef) {
            let text = self.nullish_word(o, "null");
            let rv = self.rt_call("ts_ins_word", vec![text], Ty::Void, Repr::Int);
            self.emit(StmtKind::Eval(rv));
            return Ok(());
        }
        // `T | null` inside a container branches exactly as it does at the top
        // level; only what is emitted on each arm differs.
        if let Ty::Opt(inner, n) = ty {
            let inner = (**inner).clone();
            let done = self.fresh();
            let present = self.fresh();
            if n.undef {
                let is_undef = self.into_temp(
                    RValue::Binary(BinOp::Eq, o.clone(), Operand::Const(Const::Undef)),
                    Ty::Bool,
                    Repr::Int,
                );
                let b1 = self.fresh();
                let next = self.fresh();
                self.terminate(Term::If { cond: is_undef, then: b1, else_: next });
                self.start(b1);
                word(self, "undefined");
                self.terminate(Term::Goto(done));
                self.start(next);
            }
            if n.null {
                let is_null = self.into_temp(
                    RValue::Binary(BinOp::Eq, o.clone(), Operand::Const(Const::Null)),
                    Ty::Bool,
                    Repr::Int,
                );
                let b2 = self.fresh();
                self.terminate(Term::If { cond: is_null, then: b2, else_: present });
                self.start(b2);
                word(self, "null");
                self.terminate(Term::Goto(done));
            } else {
                self.terminate(Term::Goto(present));
            }
            self.start(present);
            let (urv, ut, ur) =
                self.convert(RValue::Use(o), ty.clone(), repr, &inner, Repr::F64);
            let uo = self.materialise(urv, ut.clone(), ur);
            if ut.is_opt() {
                word(self, "[Object]");
            } else {
                self.ins_one(uo, &ut, ur)?;
            }
            self.terminate(Term::Goto(done));
            self.start(done);
            return Ok(());
        }

        match ty.inner().clone() {
            Ty::Str | Ty::StrLit(_) | Ty::StrSet(_) => {
                let rv = self.rt_call("ts_ins_str", vec![o], Ty::Void, Repr::Int);
                self.emit(StmtKind::Eval(rv));
            }
            Ty::Bool | Ty::BoolLit(_) => {
                let rv = self.rt_call("ts_ins_bool", vec![o], Ty::Void, Repr::Int);
                self.emit(StmtKind::Eval(rv));
            }
            Ty::Num | Ty::NumSet(_) => {
                let helper = if repr == Repr::Int { "ts_ins_int" } else { "ts_ins_num" };
                let rv = self.rt_call(helper, vec![o], Ty::Void, Repr::Int);
                self.emit(StmtKind::Eval(rv));
            }
            // The digits and an `n`, which is what the inspector writes and
            // not what a string conversion answers: `String(10n)` is `"10"`.
            Ty::BigInt => {
                let s = self.rt_call("ts_bigint_inspect", vec![o], Ty::Str, Repr::F64);
                let sv = self.materialise(s, Ty::Str, Repr::F64);
                let rv = self.rt_call("ts_ins_word", vec![sv], Ty::Void, Repr::Int);
                self.emit(StmtKind::Eval(rv));
            }
            // A symbol prints as what `toString` answers, bare rather than
            // quoted and at every depth: `Symbol(a)` inside an array is the
            // same word it is on its own.
            Ty::Symbol => {
                let s = self.rt_call("ts_symbol_to_string", vec![o], Ty::Str, Repr::F64);
                let sv = self.materialise(s, Ty::Str, Repr::F64);
                let rv = self.rt_call("ts_ins_word", vec![sv], Ty::Void, Repr::Int);
                self.emit(StmtKind::Eval(rv));
            }
            // `/ab+c/gi`, which is one word rather than a list: node writes
            // the pattern back out at every depth and never expands it.
            // Node prints a date as its ISO form, bare rather than quoted,
            // and an invalid one as `Invalid Date`. It used to be refused
            // outright, which nothing reached until a postgres `timestamptz`
            // became a `Date` and `console.log(rows)` was the first thing
            // anybody wrote.
            Ty::Date => {
                let s = self.rt_call("ts_date_inspect", vec![o], Ty::Str, Repr::F64);
                let sv = self.materialise(s, Ty::Str, Repr::F64);
                let rv = self.rt_call("ts_ins_word", vec![sv], Ty::Void, Repr::Int);
                self.emit(StmtKind::Eval(rv));
            }
            Ty::RegExp => {
                let s = self.rt_call("ts_regexp_to_str", vec![o.clone()], Ty::Str, Repr::F64);
                let sv = self.materialise(s, Ty::Str, Repr::F64);
                let plain = self.ins_if_hidden();
                let at = self.rt_call("ts_regexp_last_index", vec![o], Ty::Num, Repr::F64);
                let at = self.materialise(at, Ty::Num, Repr::F64);
                self.ins_last_index(sv.clone(), at)?;
                let after = self.ins_otherwise(plain);
                let rv = self.rt_call("ts_ins_word", vec![sv], Ty::Void, Repr::Int);
                self.emit(StmtKind::Eval(rv));
                self.terminate(Term::Goto(after));
                self.start(after);
            }
            // `AbortSignal { aborted: false }`, which is all node shows of one.
            Ty::Signal => {
                let pre = self.intern("AbortSignal ");
                let rv = self.rt_call("ts_ins_brace", vec![Operand::Const(Const::Str(pre))], Ty::Void, Repr::Int);
                self.emit(StmtKind::Eval(rv));
                let begin = self.rt_call("ts_ins_begin", vec![Operand::Const(Const::Int(0))], Ty::Void, Repr::Int);
                self.emit(StmtKind::Eval(begin));
                let k = self.intern("aborted");
                let rv = self.rt_call("ts_ins_key", vec![Operand::Const(Const::Str(k))], Ty::Void, Repr::Int);
                self.emit(StmtKind::Eval(rv));
                let aborted = self.rt_call("ts_signal_aborted", vec![o.clone()], Ty::Bool, Repr::Int);
                let aborted = self.into_temp(aborted, Ty::Bool, Repr::Int);
                let rv = self.rt_call("ts_ins_bool", vec![aborted], Ty::Void, Repr::Int);
                self.emit(StmtKind::Eval(rv));
                call0(self, "ts_ins_end");
            }
            // `Blob { size: 3, type: 'x/y' }` and a `File` with its name and
            // `lastModified` after them: an object group under the class's
            // name, so node's line-breaking applies to it as to any object.
            Ty::Blob | Ty::File => {
                let is_file = ty.inner() == &Ty::File;
                let pre = self.intern(if is_file { "File " } else { "Blob " });
                let rv = self.rt_call("ts_ins_brace", vec![Operand::Const(Const::Str(pre))], Ty::Void, Repr::Int);
                self.emit(StmtKind::Eval(rv));
                let begin = self.rt_call("ts_ins_begin", vec![Operand::Const(Const::Int(0))], Ty::Void, Repr::Int);
                self.emit(StmtKind::Eval(begin));
                let key = |b: &mut Self, name: &str| {
                    let k = b.intern(name);
                    let rv = b.rt_call("ts_ins_key", vec![Operand::Const(Const::Str(k))], Ty::Void, Repr::Int);
                    b.emit(StmtKind::Eval(rv));
                };
                key(self, "size");
                let size = self.rt_call("ts_blob_size", vec![o.clone()], Ty::Num, Repr::F64);
                let size = self.materialise(size, Ty::Num, Repr::F64);
                let rv = self.rt_call("ts_ins_num", vec![size], Ty::Void, Repr::Int);
                self.emit(StmtKind::Eval(rv));
                key(self, "type");
                let t = self.rt_call("ts_blob_type", vec![o.clone()], Ty::Str, Repr::F64);
                let t = self.materialise(t, Ty::Str, Repr::F64);
                let rv = self.rt_call("ts_ins_str", vec![t], Ty::Void, Repr::Int);
                self.emit(StmtKind::Eval(rv));
                if is_file {
                    key(self, "name");
                    let n = self.rt_call("ts_file_name", vec![o.clone()], Ty::Str, Repr::F64);
                    let n = self.materialise(n, Ty::Str, Repr::F64);
                    let rv = self.rt_call("ts_ins_str", vec![n], Ty::Void, Repr::Int);
                    self.emit(StmtKind::Eval(rv));
                    key(self, "lastModified");
                    let lm = self.rt_call("ts_file_last_modified", vec![o], Ty::Num, Repr::F64);
                    let lm = self.materialise(lm, Ty::Num, Repr::F64);
                    let rv = self.rt_call("ts_ins_num", vec![lm], Ty::Void, Repr::Int);
                    self.emit(StmtKind::Eval(rv));
                }
                call0(self, "ts_ins_end");
            }
            // The same, for a pattern the builder compiled. There is no
            // object to ask and nothing to ask it: the answer was decided
            // where the pattern was written, and the operand a pattern carries
            // is that answer already interned.
            // Under `showHidden` node shows the one own property a pattern
            // has, which for one compiled where it is written is always 0.
            Ty::Regex => {
                let plain = self.ins_if_hidden();
                let zero = Operand::Const(Const::F64(0f64.to_bits()));
                self.ins_last_index(o.clone(), zero)?;
                let after = self.ins_otherwise(plain);
                let rv = self.rt_call("ts_ins_word", vec![o], Ty::Void, Repr::Int);
                self.emit(StmtKind::Eval(rv));
                self.terminate(Term::Goto(after));
                self.start(after);
            }
            Ty::Array(_) | Ty::MatchResult | Ty::TemplateStrings | Ty::TypedArray(_) => {
                // A typed array walks as an array does, its payload being one
                // and its elements a `number`. What it adds is the name and
                // the length in front of the brackets, which is what node
                // writes for one and does not write for an ordinary array.
                let prim = match ty.inner() {
                    Ty::TypedArray(p) => Some(*p),
                    _ => None,
                };
                // A `Buffer` writes `<Buffer 01 02>`, which is not a list in
                // brackets at all and so is not this walk: it is one string
                // the runtime builds, and it does not change with depth.
                if prim == Some(crate::ty::Prim::U8B) {
                    let s = self.rt_call("ts_buf_inspect", vec![o], Ty::Str, Repr::F64);
                    let sv = self.materialise(s, Ty::Str, Repr::F64);
                    let rv = self.rt_call("ts_ins_word", vec![sv], Ty::Void, Repr::Int);
                    self.emit(StmtKind::Eval(rv));
                    return Ok(());
                }
                // node stops at `depth: 2` and writes the kind in brackets.
                self.ins_deep_word(&match prim {
                    Some(p) => format!("[{}]", p.name()),
                    None => "[Array]".to_string(),
                });
                // A match result is an array of the groups and prints as one,
                // with the two properties node hangs off it after the elements.
                let is_match = matches!(ty.inner(), Ty::MatchResult);
                let elem: Arc<Ty> = match ty.inner() {
                    Ty::Array(e) => Arc::clone(e),
                    Ty::TypedArray(p) => Arc::new(p.elem_ty()),
                    Ty::TemplateStrings => Arc::new(Ty::Str),
                    _ => Arc::from(Box::new(Ty::Str.opt())),
                };
                let elem_repr = match prim {
                    Some(p) => p.repr(),
                    None => self.a.elem_repr(&elem),
                };
                let begin = self.rt_call(
                    "ts_ins_begin",
                    vec![Operand::Const(Const::Int(1))],
                    Ty::Void,
                    Repr::Int,
                );
                self.emit(StmtKind::Eval(begin));
                let len = self.into_temp(RValue::Len(o.clone()), Ty::Num, Repr::Int);
                let len_all = len.clone();
                if let Some(p) = prim {
                    self.ins_named_base(p.name(), len.clone(), Repr::Int)?;
                }
                // `maxArrayLength`, and the count of what was left out.
                let cap = Operand::Const(Const::Int(self.ins_max_array));
                let over = self.into_temp(
                    RValue::Binary(BinOp::Gt, len.clone(), cap.clone()),
                    Ty::Bool,
                    Repr::Int,
                );
                let stop = self.temp(Ty::Num, Repr::Int);
                let more = self.temp(Ty::Num, Repr::Int);
                let big = self.fresh();
                let small = self.fresh();
                let after = self.fresh();
                self.terminate(Term::If { cond: over, then: big, else_: small });
                self.start(big);
                self.emit(StmtKind::Assign(Place::Local(stop), RValue::Use(cap.clone())));
                self.emit(StmtKind::Assign(
                    Place::Local(more),
                    RValue::Binary(BinOp::Sub, len.clone(), cap),
                ));
                self.terminate(Term::Goto(after));
                self.start(small);
                self.emit(StmtKind::Assign(Place::Local(stop), RValue::Use(len)));
                self.emit(StmtKind::Assign(
                    Place::Local(more),
                    RValue::Use(Operand::Const(Const::Int(0))),
                ));
                self.terminate(Term::Goto(after));
                self.start(after);

                let Some(base) = o.local() else {
                    return err(self.file, Span::default(), "this array cannot be printed yet");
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
                let cond = self.into_temp(
                    RValue::Binary(
                        BinOp::Lt,
                        Operand::Copy(Place::Local(idx)),
                        Operand::Copy(Place::Local(stop)),
                    ),
                    Ty::Bool,
                    Repr::Int,
                );
                self.terminate(Term::If { cond, then: body_b, else_: exit });
                self.start(body_b);
                let load = RValue::Load(Place::Index {
                    base,
                    index: Box::new(Operand::Copy(Place::Local(idx))),
                });
                // The `BigInt64Array` pair loads its payload raw and builds
                // the value from it, so what is printed is what the load
                // answers rather than the load.
                let (load, et, er) = match prim {
                    Some(p) => self.elem_after_load(p, load),
                    None => (load, (*elem).clone(), elem_repr),
                };
                let ev = self.into_temp(load, et.clone(), er);
                self.ins_one(ev, &et, er)?;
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
                let rv = self.rt_call(
                    "ts_ins_more",
                    vec![Operand::Copy(Place::Local(more))],
                    Ty::Void,
                    Repr::Int,
                );
                self.emit(StmtKind::Eval(rv));
                let plain = self.ins_if_hidden();
                self.ins_hidden_entries(&o, prim, len_all)?;
                let after = self.ins_otherwise(plain);
                self.terminate(Term::Goto(after));
                self.start(after);
                if is_match {
                    // The plain array of every match, which a `g` match over a
                    // pattern built at run time answers, prints as an array.
                    let carries = self.rt_call("ts_match_carries", vec![o.clone()], Ty::Bool, Repr::Int);
                    let carries = self.into_temp(carries, Ty::Bool, Repr::Int);
                    let props = self.fresh();
                    let done = self.fresh();
                    self.terminate(Term::If { cond: carries, then: props, else_: done });
                    self.start(props);
                    for (key, helper) in
                        [("index", "ts_match_index"), ("input", "ts_match_input")]
                    {
                        let k = self.intern(key);
                        let rv = self.rt_call(
                            "ts_ins_key",
                            vec![Operand::Const(Const::Str(k))],
                            Ty::Void,
                            Repr::Int,
                        );
                        self.emit(StmtKind::Eval(rv));
                        let (vt, vr) = if helper == "ts_match_index" {
                            (Ty::Num, Repr::F64)
                        } else {
                            (Ty::Str, Repr::F64)
                        };
                        let v = self.rt_call(helper, vec![o.clone()], vt.clone(), vr);
                        let v = self.into_temp(v, vt.clone(), vr);
                        self.ins_one(v, &vt, vr)?;
                    }
                    let k = self.intern("groups");
                    let rv = self.rt_call(
                        "ts_ins_key",
                        vec![Operand::Const(Const::Str(k))],
                        Ty::Void,
                        Repr::Int,
                    );
                    self.emit(StmtKind::Eval(rv));
                    // The named groups, which node writes with the prototype it
                    // made the object without, or `undefined` where the pattern
                    // declared none.
                    let dict = Ty::Dict(Arc::new(Ty::Str.opt()));
                    let g = self.rt_call(
                        "ts_match_groups",
                        vec![o],
                        dict.clone().opt(),
                        Repr::F64,
                    );
                    let g = self.into_temp(g, dict.clone().opt(), Repr::F64);
                    let none = self.into_temp(
                        RValue::Binary(BinOp::Eq, g.clone(), Operand::Const(Const::Undef)),
                        Ty::Bool,
                        Repr::Int,
                    );
                    let miss = self.fresh();
                    let have = self.fresh();
                    let join = self.fresh();
                    self.terminate(Term::If { cond: none, then: miss, else_: have });
                    self.start(miss);
                    word(self, "undefined");
                    self.terminate(Term::Goto(join));
                    self.start(have);
                    let pre = self.intern("[Object: null prototype] ");
                    let rv = self.rt_call(
                        "ts_ins_pre",
                        vec![Operand::Const(Const::Str(pre))],
                        Ty::Void,
                        Repr::Int,
                    );
                    self.emit(StmtKind::Eval(rv));
                    self.ins_one(g, &dict, Repr::F64)?;
                    self.terminate(Term::Goto(join));
                    self.start(join);
                    self.terminate(Term::Goto(done));
                    self.start(done);
                }
                call0(self, "ts_ins_end");
            }
            Ty::Tuple(items) => {
                self.ins_deep_word("[Array]");
                let Ty::Tuple(_) = ty.inner() else { unreachable!() };
                let begin = self.rt_call(
                    "ts_ins_begin",
                    vec![Operand::Const(Const::Int(1))],
                    Ty::Void,
                    Repr::Int,
                );
                self.emit(StmtKind::Eval(begin));
                self.walk_tuple(&o, &items, |b, _, ty, load| {
                    let field = b.materialise(load, ty.clone(), Repr::F64);
                    b.ins_one(field, ty, Repr::F64)
                })?;
                call0(self, "ts_ins_end");
            }
            Ty::Shape(sh) => {
                self.ins_deep_word("[Object]");
                self.ins_layout_called(o, sh)?;
            }
            // A discriminated union prints as whichever member the layout
            // number in its header says it is.
            Ty::Union(_) => {
                let of = ty.inner().clone();
                self.dispatch_members(o, &of, Ty::Void, Repr::Int, Span::default(), |b, value, member| {
                    b.ins_one(value, &member, Repr::F64)?;
                    Ok((RValue::Use(Operand::Const(Const::Undef)), Ty::Void, Repr::Int))
                })?;
            }
            // A tagged value prints as whichever shape it holds. The tag is
            // the same word the release and `typeof` read, so this is the
            // switch those are and not a second kind of dispatch.
            Ty::Sum(_) | Ty::Unknown => {
                let of = ty.clone();
                let members = self.a.tagged_members(&of).unwrap_or_default();
                let done = self.fresh();
                let absent = self.into_temp(
                    RValue::Binary(BinOp::Eq, o.clone(), Operand::Const(Const::Undef)),
                    Ty::Bool,
                    Repr::Int,
                );
                let gone = self.fresh();
                let here = self.fresh();
                self.terminate(Term::If { cond: absent, then: gone, else_: here });
                self.start(gone);
                word(self, "undefined");
                self.terminate(Term::Goto(done));
                self.start(here);
                let tag = self.into_temp(RValue::SumTag(o.clone()), Ty::Num, Repr::Int);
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
                    if m == Ty::Described {
                        self.inspect_described(o.clone(), &of, true)?;
                        self.terminate(Term::Goto(join));
                        continue;
                    }
                    // A member comes out of the cell in the form it went in,
                    // and a `number` goes in as a double. Asking the element
                    // representation instead read a cell of sixty-four bits as
                    // an integer, so `0.1` printed as `0`.
                    let mr = Repr::F64;
                    let inner = self.tagged_member_read(&of, &m, o.clone(), mr);
                    self.ins_one(inner, &m, mr)?;
                    self.terminate(Term::Goto(join));
                }
                self.start(default);
                word(self, "undefined");
                self.terminate(Term::Goto(join));
                self.start(join);
                self.terminate(Term::Goto(done));
                self.start(done);
            }
            // A record prints as the object it is: no `Record(n)` prefix and
            // no arrows, because in JavaScript it *is* an object and node has
            // no idea a table is what holds it.
            Ty::Dict(vt) => {
                self.ins_deep_word("[Object]");
                let vt = (*vt).clone();
                // `[Object: null prototype] ` where the table says so, which
                // is what `querystring.parse` answers and what node prints in
                // front of one. The type cannot say it, so the value is asked;
                // an ordinary record answers no and writes nothing.
                let pre = self.rt_call(
                    "ts_ins_null_proto",
                    vec![o.clone()],
                    Ty::Void,
                    Repr::Int,
                );
                self.emit(StmtKind::Eval(pre));
                let begin = self.rt_call(
                    "ts_ins_begin",
                    vec![Operand::Const(Const::Int(0))],
                    Ty::Void,
                    Repr::Int,
                );
                self.emit(StmtKind::Eval(begin));
                let ka = self.ins_snapshot(o.clone(), "ts_record_keys", &Ty::Str)?;
                let values = self.record_values(&o, &vt);
                let va = self.ins_snapshot(o, values, &vt)?;
                let vr = self.a.elem_repr(&vt);
                self.ins_pairs(ka, va, &Ty::Str, Repr::F64, &vt, vr, true)?;
                call0(self, "ts_ins_end");
            }
            Ty::Map(kt, vt) => {
                self.ins_deep_word("[Object]");
                let (kt, vt) = ((*kt).clone(), (*vt).clone());
                let begin = self.rt_call(
                    "ts_ins_begin",
                    vec![Operand::Const(Const::Int(0))],
                    Ty::Void,
                    Repr::Int,
                );
                self.emit(StmtKind::Eval(begin));
                self.ins_sized_base(o.clone(), "Map")?;
                let ka = self.ins_snapshot(o.clone(), "ts_map_keys", &kt)?;
                let va = self.ins_snapshot(o, "ts_map_values", &vt)?;
                let kr = self.a.elem_repr(&kt);
                let vr = self.a.elem_repr(&vt);
                self.ins_pairs(ka, va, &kt, kr, &vt, vr, false)?;
                call0(self, "ts_ins_end");
            }
            Ty::Set(et) => {
                self.ins_deep_word("[Object]");
                let et = (*et).clone();
                let begin = self.rt_call(
                    "ts_ins_begin",
                    vec![Operand::Const(Const::Int(0))],
                    Ty::Void,
                    Repr::Int,
                );
                self.emit(StmtKind::Eval(begin));
                self.ins_sized_base(o.clone(), "Set")?;
                // A set's snapshot is its keys, the payload being a map whose
                // values nothing reads.
                let ea = self.ins_snapshot(o, "ts_map_keys", &et)?;
                let er = self.a.elem_repr(&et);
                self.ins_pairs(ea, None, &et, er, &et, er, false)?;
                call0(self, "ts_ins_end");
            }
            Ty::Class(class) => self.ins_class_called(o, &class)?,
            Ty::Fn(_) => {
                let helper = self.inspect_fn_helper()?;
                self.emit(StmtKind::Eval(RValue::Call { func: Callee::Static(helper), args: vec![o] }));
            }
            // node's own classes, printed by the runtime that holds what each
            // field reads: a body is described rather than made, so printing
            // a response leaves it to be read.
            Ty::Response | Ty::Headers | Ty::SearchParams | Ty::ReadableStream(_) => {
                let helper = match ty.inner() {
                    Ty::Response => "ts_ins_response",
                    Ty::Headers => "ts_ins_headers",
                    Ty::SearchParams => "ts_ins_params",
                    _ => "ts_ins_stream",
                };
                let rv = self.rt_call(helper, vec![o], Ty::Void, Repr::Int);
                self.emit(StmtKind::Eval(rv));
            }
            // A view prints as the value it holds, which is the value's own
            // type and every property it has.
            Ty::Iface(view) => self.view_walk(o, view, crate::build::witness::PropertyAccess::Inspect),
            // A zlib stream's `_handle`, node's `binding.Zlib`, whose own
            // fields are the C++ object's and print as none.
            Ty::Zlib => word(self, "Zlib {}"),
            // node's `HTTPParser` binding, the same: its fields are C's.
            Ty::HttpParser => word(self, "HTTPParser {}"),
            Ty::Http2Session => word(self, "Http2Session {}"),
            Ty::QuicEndpoint => word(self, "QuicEndpoint {}"),
            Ty::QuicSession => word(self, "QuicSession {}"),
            Ty::JsValue => word(self, "JsValue {}"),
            Ty::GpuValue => word(self, "GPUValue {}"),
            Ty::SkiaValue => word(self, "SkiaValue {}"),
            Ty::AudioValue => word(self, "AudioValue {}"),
            Ty::MediaValue => word(self, "MediaValue {}"),
            Ty::Promise(_) => word(self, "Promise { <pending> }"),
            // A generator object prints as node's does: its tag and no
            // properties of its own.
            Ty::Gen(..) => word(self, "Object [Generator] {}"),
            Ty::AsyncGen(_) => word(self, "Object [AsyncGenerator] {}"),
            Ty::PortEvent(_) => word(self, "MessageEvent {}"),
            Ty::Module(crate::loader::Dep::Builtin(name)) => {
                let label = format!("Object [{name}] {{}}");
                word(self, &label);
            }
            Ty::Module(_) => word(self, "[Module] {}"),
            Ty::Error | Ty::Never => word(self, "undefined"),
            other if crate::ty::builtin(&other).is_some() => {
                let label = format!("{other} {{}}");
                word(self, &label);
            }
            other => {
                return err(
                    self.file,
                    Span::default(),
                    format!("console.log cannot print a `{other}`"),
                );
            }
        }
        Ok(())
    }

    /// A function as node writes one: what it is and its name, and after it
    /// the properties a program set on it; under `showHidden` its `length`,
    /// its `name` and, for one with a prototype, the prototype, whose
    /// `constructor` is the function again.
    fn ins_function(&mut self, o: Operand) -> R<()> {
        self.fn_meta_used = true;
        let str_const = |b: &mut Self, s: &str| Operand::Const(Const::Str(b.intern(s)));
        let header = self.rt_call("ts_fn_inspect", vec![o.clone()], Ty::Str, Repr::F64);
        let header = self.materialise(header, Ty::Str, Repr::F64);
        let keys_ty = Ty::Array(Arc::new(Ty::Str));
        let keys = self.rt_call("ts_function_property_keys", vec![o.clone()], keys_ty.clone(), Repr::F64);
        let keys = self.materialise(keys, keys_ty, Repr::F64);
        let count = self.into_temp(RValue::Len(keys.clone()), Ty::Num, Repr::Int);
        let join = self.fresh();
        let hidden = self.ins_showing_hidden();
        // Past the depth node walks to, a function with properties is its
        // constructor's name and nothing of it is read: the walk below reads
        // each property as `unknown`, which may hold a function again.
        let within = self.ins_past();
        {
            let none = self.into_temp(RValue::Binary(BinOp::Eq, count.clone(), Operand::Const(Const::Int(0))), Ty::Bool, Repr::Int);
            let (bare, brief) = (self.fresh(), self.fresh());
            self.terminate(Term::If { cond: none, then: bare, else_: brief });
            self.start(bare);
            let rv = self.rt_call("ts_ins_word", vec![header.clone()], Ty::Void, Repr::Int);
            self.emit(StmtKind::Eval(rv));
            self.terminate(Term::Goto(join));
            self.start(brief);
            let word = self.rt_call("ts_fn_inspect_brief", vec![o.clone()], Ty::Str, Repr::F64);
            let word = self.materialise(word, Ty::Str, Repr::F64);
            let rv = self.rt_call("ts_ins_word", vec![word], Ty::Void, Repr::Int);
            self.emit(StmtKind::Eval(rv));
            self.terminate(Term::Goto(join));
        }
        self.start(within);
        {
            let none = self.into_temp(RValue::Binary(BinOp::Eq, count, Operand::Const(Const::Int(0))), Ty::Bool, Repr::Int);
            let shown = self.into_temp(RValue::Binary(BinOp::Eq, hidden.clone(), Operand::Const(Const::Bool(false))), Ty::Bool, Repr::Int);
            let none = self.into_temp(RValue::Binary(BinOp::BitAnd, none, shown), Ty::Bool, Repr::Int);
            let (bare, full) = (self.fresh(), self.fresh());
            self.terminate(Term::If { cond: none, then: bare, else_: full });
            self.start(bare);
            let rv = self.rt_call("ts_ins_word", vec![header.clone()], Ty::Void, Repr::Int);
            self.emit(StmtKind::Eval(rv));
            self.terminate(Term::Goto(join));
            self.start(full);
        }
        // A function with a prototype is the prototype's `constructor`, which
        // node marks as a reference back to it.
        let prototype_kind = self.rt_call("ts_fn_prototype_kind", vec![o.clone()], Ty::Num, Repr::Int);
        let prototype_kind = self.into_temp(prototype_kind, Ty::Num, Repr::Int);
        let prototype = self.into_temp(
            RValue::Binary(BinOp::Eq, prototype_kind.clone(), Operand::Const(Const::Int(1))),
            Ty::Bool,
            Repr::Int,
        );
        let reference = self.temp(Ty::Num, Repr::F64);
        let head = self.temp(Ty::Str, Repr::F64);
        let space = str_const(self, " ");
        let (marked, plain, headed) = (self.fresh(), self.fresh(), self.fresh());
        let cond = self.into_temp(RValue::Binary(BinOp::BitAnd, prototype, hidden.clone()), Ty::Bool, Repr::Int);
        self.terminate(Term::If { cond, then: marked, else_: plain });
        self.start(marked);
        let n = self.rt_call("ts_ins_next_ref", vec![], Ty::Num, Repr::F64);
        self.emit(StmtKind::Assign(Place::Local(reference), n));
        let n = self.to_string_op(Operand::Copy(Place::Local(reference)), &Ty::Num, Repr::F64, Span::default())?;
        let open = str_const(self, "<ref *");
        let close = str_const(self, "> ");
        let text = self.concat_strings(vec![open, n, close, header.clone(), space.clone()]);
        self.emit(StmtKind::Assign(Place::Local(head), RValue::Use(text)));
        self.terminate(Term::Goto(headed));
        self.start(plain);
        let text = self.rt_call("ts_str_concat", vec![header, space], Ty::Str, Repr::F64);
        self.emit(StmtKind::Assign(Place::Local(head), text));
        self.terminate(Term::Goto(headed));
        self.start(headed);
        let rv = self.rt_call("ts_ins_brace", vec![Operand::Copy(Place::Local(head))], Ty::Void, Repr::Int);
        self.emit(StmtKind::Eval(rv));
        let rv = self.rt_call("ts_ins_begin", vec![Operand::Const(Const::Int(0))], Ty::Void, Repr::Int);
        self.emit(StmtKind::Eval(rv));
        let base = keys.local().expect("a materialised array");
        self.each_index(&keys, |b, index| {
            let key = b.into_temp(RValue::Load(Place::Index { base, index: Box::new(index) }), Ty::Str, Repr::F64);
            let rv = b.rt_call("ts_ins_key", vec![key.clone()], Ty::Void, Repr::Int);
            b.emit(StmtKind::Eval(rv));
            let value = b.rt_call("ts_function_property_get", vec![o.clone(), key, Operand::Const(Const::Int(1))], Ty::Unknown, Repr::F64);
            let value = b.materialise(value, Ty::Unknown, Repr::F64);
            b.ins_one(value, &Ty::Unknown, Repr::F64)
        })?;
        {
            let (shown, plain) = (self.fresh(), self.fresh());
            self.terminate(Term::If { cond: hidden, then: shown, else_: plain });
            self.start(shown);
            let key = |b: &mut Self, name: &str| {
                let k = str_const(b, name);
                let rv = b.rt_call("ts_ins_hidden_key", vec![k], Ty::Void, Repr::Int);
                b.emit(StmtKind::Eval(rv));
            };
            key(self, "length");
            let length = self.rt_call("ts_fn_length", vec![o.clone()], Ty::Num, Repr::F64);
            let length = self.materialise(length, Ty::Num, Repr::F64);
            self.ins_one(length, &Ty::Num, Repr::F64)?;
            key(self, "name");
            let name = self.rt_call("ts_fn_name", vec![o.clone()], Ty::Str, Repr::F64);
            let name = self.materialise(name, Ty::Str, Repr::F64);
            self.ins_one(name, &Ty::Str, Repr::F64)?;
            // An ordinary function's prototype is an object whose
            // `constructor` is the function, and a generator's is the object
            // its calls inherit from, which names what it makes.
            let (ordinary, generator, async_generator, none) = (self.fresh(), self.fresh(), self.fresh(), self.fresh());
            self.terminate(Term::Switch {
                scrutinee: prototype_kind,
                arms: vec![(Const::Int(1), ordinary), (Const::Int(2), generator), (Const::Int(3), async_generator)],
                default: none,
            });
            self.start(ordinary);
            key(self, "prototype");
            let rv = self.rt_call("ts_ins_begin", vec![Operand::Const(Const::Int(0))], Ty::Void, Repr::Int);
            self.emit(StmtKind::Eval(rv));
            key(self, "constructor");
            let n = self.to_string_op(Operand::Copy(Place::Local(reference)), &Ty::Num, Repr::F64, Span::default())?;
            let open = str_const(self, "[Circular *");
            let close = str_const(self, "]");
            let word = self.concat_strings(vec![open, n, close]);
            let rv = self.rt_call("ts_ins_word", vec![word], Ty::Void, Repr::Int);
            self.emit(StmtKind::Eval(rv));
            let rv = self.rt_call("ts_ins_end", vec![], Ty::Void, Repr::Int);
            self.emit(StmtKind::Eval(rv));
            self.terminate(Term::Goto(none));
            for (block, made) in [(generator, "Generator"), (async_generator, "AsyncGenerator")] {
                self.start(block);
                key(self, "prototype");
                let brace = str_const(self, &format!("Object [{made}] "));
                let rv = self.rt_call("ts_ins_brace", vec![brace], Ty::Void, Repr::Int);
                self.emit(StmtKind::Eval(rv));
                let rv = self.rt_call("ts_ins_begin", vec![Operand::Const(Const::Int(0))], Ty::Void, Repr::Int);
                self.emit(StmtKind::Eval(rv));
                key(self, "Symbol(Symbol.toStringTag)");
                let tag = str_const(self, made);
                self.ins_one(tag, &Ty::Str, Repr::F64)?;
                let rv = self.rt_call("ts_ins_end", vec![], Ty::Void, Repr::Int);
                self.emit(StmtKind::Eval(rv));
                self.terminate(Term::Goto(none));
            }
            self.start(none);
            let tag = self.rt_call("ts_fn_tag", vec![o.clone()], Ty::Str, Repr::F64);
            let tag = self.materialise(tag, Ty::Str, Repr::F64);
            let tag_len = self.into_temp(RValue::Len(tag.clone()), Ty::Num, Repr::Int);
            let tagged = self.into_temp(RValue::Binary(BinOp::Gt, tag_len, Operand::Const(Const::Int(0))), Ty::Bool, Repr::Int);
            let (yes, no) = (self.fresh(), self.fresh());
            self.terminate(Term::If { cond: tagged, then: yes, else_: no });
            self.start(yes);
            key(self, "Symbol(Symbol.toStringTag)");
            self.ins_one(tag, &Ty::Str, Repr::F64)?;
            self.terminate(Term::Goto(no));
            self.start(no);
            self.terminate(Term::Goto(plain));
            self.start(plain);
        }
        let rv = self.rt_call("ts_ins_end", vec![], Ty::Void, Repr::Int);
        self.emit(StmtKind::Eval(rv));
        self.terminate(Term::Goto(join));
        self.start(join);
        Ok(())
    }

    /// A pattern as `showHidden` writes it: its source, then `lastIndex`.
    fn ins_last_index(&mut self, text: Operand, at: Operand) -> R<()> {
        let space = Operand::Const(Const::Str(self.intern(" ")));
        let head = self.rt_call("ts_str_concat", vec![text, space], Ty::Str, Repr::F64);
        let head = self.materialise(head, Ty::Str, Repr::F64);
        let rv = self.rt_call("ts_ins_brace", vec![head], Ty::Void, Repr::Int);
        self.emit(StmtKind::Eval(rv));
        let rv = self.rt_call("ts_ins_begin", vec![Operand::Const(Const::Int(0))], Ty::Void, Repr::Int);
        self.emit(StmtKind::Eval(rv));
        let key = Operand::Const(Const::Str(self.intern("lastIndex")));
        let rv = self.rt_call("ts_ins_hidden_key", vec![key], Ty::Void, Repr::Int);
        self.emit(StmtKind::Eval(rv));
        self.ins_one(at, &Ty::Num, Repr::F64)?;
        let rv = self.rt_call("ts_ins_end", vec![], Ty::Void, Repr::Int);
        self.emit(StmtKind::Eval(rv));
        Ok(())
    }

    fn concat_strings(&mut self, parts: Vec<Operand>) -> Operand {
        let mut parts = parts.into_iter();
        let mut acc = parts.next().unwrap_or_else(|| Operand::Const(Const::Str(self.intern(""))));
        for part in parts {
            let rv = self.rt_call("ts_str_concat", vec![acc, part], Ty::Str, Repr::F64);
            acc = self.materialise(rv, Ty::Str, Repr::F64);
        }
        acc
    }

    /// A class instance as node writes one, by the class the value is rather
    /// than the one its type names: where subclasses of that one are made, the
    /// object's header says which, and each prints its own fields.
    fn ins_class(&mut self, o: Operand, class: &str) -> R<()> {
        let candidates: Vec<String> = self.a.class_order.iter()
            .filter(|k| self.a.instantiated.contains(*k) && crate::infer::Infer::derives_from(self.a, k, class))
            .cloned()
            .collect();
        if candidates.len() <= 1 || !self.a.classes.get(class).is_some_and(|c| c.polymorphic) {
            let k = candidates.first().filter(|k| k.as_str() == class).cloned().unwrap_or_else(|| class.to_string());
            return self.ins_instance_called(o, &k);
        }
        let which = self.into_temp(RValue::UnionIndex(o.clone()), Ty::Num, Repr::Int);
        let join = self.fresh();
        let default = self.fresh();
        let mut arms: Vec<(Const, BlockId)> = Vec::new();
        let mut plan: Vec<(BlockId, String)> = Vec::new();
        for k in candidates {
            let Some(id) = self.a.layout_id(&FieldOwner::Class(k.clone())) else { continue };
            let block = self.fresh();
            arms.push((Const::Int(i64::from(id)), block));
            plan.push((block, k));
        }
        self.terminate(Term::Switch { scrutinee: which, arms, default });
        for (block, k) in plan {
            self.start(block);
            self.ins_instance_called(o.clone(), &k)?;
            self.terminate(Term::Goto(join));
        }
        self.start(default);
        self.ins_instance_called(o, class)?;
        self.terminate(Term::Goto(join));
        self.start(join);
        Ok(())
    }

    /// The name node gives a class, which is the one its declaration wrote:
    /// the key this compiler files it under may carry a suffix telling two of
    /// one name apart, or be the node of a class written inside a function.
    pub(in crate::build) fn class_js_name(&self, key: &str) -> String {
        if key == crate::infer::decl::ERRNO_ERROR {
            return "Error".into();
        }
        // An object `Object.create` made out of a plain object, whose
        // constructor is still `Object`.
        if self.a.proto_parents.contains_key(key) {
            return String::new();
        }
        if let Some(inst) = self.a.class_instances.iter().find(|i| i.key == key)
            && let Some(class) = self.graph.unit(inst.file).class_at(inst.node)
        {
            return class.id.as_ref().map(|id| id.name.to_string()).unwrap_or_default();
        }
        let base = key.split('<').next().unwrap_or(key);
        match base.rsplit_once('$') {
            Some((name, n)) if !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()) => name.to_string(),
            _ => base.to_string(),
        }
    }

    /// One class's instance: its name and its own enumerable fields, the
    /// base's first and each class's in the order it declares them, which
    /// is the order the fields are defined in when the object is made. A
    /// private `#` field is not a property and is not written.
    fn ins_instance(&mut self, o: Operand, class: &str) -> R<()> {
        self.ins_closing(|b| b.ins_instance_walk(o, class))
    }

    fn ins_instance_walk(&mut self, o: Operand, class: &str) -> R<()> {
        let Some(info) = self.a.classes.get(class).cloned() else {
            return err(self.file, Span::default(), format!("console.log cannot print a `{class}`"));
        };
        if crate::infer::Infer::native_of(self.a, class).is_some() {
            let name = self.class_js_name(class);
            let w = self.intern(&format!("{name} {{}}"));
            let rv = self.rt_call("ts_ins_word", vec![Operand::Const(Const::Str(w))], Ty::Void, Repr::Int);
            self.emit(StmtKind::Eval(rv));
            return Ok(());
        }
        if self.a.builtin_error && crate::infer::Infer::derives_from(self.a, class, "Error") {
            return self.ins_error(o, class, &info);
        }
        let name = self.class_js_name(class);
        self.ins_deep_word(&format!("[{name}]"));
        if !name.is_empty() {
            let brace = self.intern(&format!("{name} "));
            let rv = self.rt_call("ts_ins_brace", vec![Operand::Const(Const::Str(brace))], Ty::Void, Repr::Int);
            self.emit(StmtKind::Eval(rv));
        }
        let rv = self.rt_call("ts_ins_begin", vec![Operand::Const(Const::Int(0))], Ty::Void, Repr::Int);
        self.emit(StmtKind::Eval(rv));
        let ty = Ty::Class(class.to_string());
        let owner = FieldOwner::Class(class.to_string());
        // A field whose arrow takes the instance as its receiver holds its
        // function once something reads it, which printing it does.
        if let Some(base) = o.local() {
            for (index, field) in info.fields.iter().enumerate() {
                if let Some(at) = self.a.receiver_field(class, &field.name) {
                    let place = Place::Field { base, index: index as u32, owner: owner.clone() };
                    self.receiver_field_value(base, place, &field.ty, at, &field.name)?;
                }
            }
        }
        for (index, field) in info.fields.iter().enumerate().filter(|(_, f)| !f.name.starts_with('#') && !info.hidden.contains(&f.name)) {
            // A property the object may not have is printed where it has it.
            let present = match o.local() {
                Some(base) if field.may_be_absent() && self.presence_of(&owner).is_some() => self.is_present(base, &owner, index as u32),
                _ => None,
            };
            let after = present.map(|present| {
                let (write, after) = (self.fresh(), self.fresh());
                self.terminate(Term::If { cond: present, then: write, else_: after });
                self.start(write);
                after
            });
            let key = self.intern(&field.name);
            let rv = self.rt_call("ts_ins_key", vec![Operand::Const(Const::Str(key))], Ty::Void, Repr::Int);
            self.emit(StmtKind::Eval(rv));
            if let Some((rv, t, r)) = self.named_field_value(&o, &ty, &field.name, Span::default())? {
                let v = self.materialise(rv, t.clone(), r);
                self.ins_one(v, &t, r)?;
            }
            if let Some(after) = after {
                self.terminate(Term::Goto(after));
                self.start(after);
            }
        }
        let rv = self.rt_call("ts_ins_end", vec![], Ty::Void, Repr::Int);
        self.emit(StmtKind::Eval(rv));
        Ok(())
    }

    /// An error as node writes one whose stack has no frames, which is every
    /// error here: `[Name: message]` in brackets, the class named in front
    /// where it is not the error's `name`, and after it the fields its class
    /// adds and a `cause` or an aggregate's `errors` where there is one.
    fn ins_error(&mut self, o: Operand, class: &str, info: &crate::infer::ClassInfo) -> R<()> {
        let ty = Ty::Class(class.to_string());
        let read = |b: &mut Self, name: &str| -> R<Option<(Operand, Ty, Repr)>> {
            Ok(b.named_field_value(&o, &ty, name, Span::default())?
                .map(|(rv, t, r)| (b.materialise(rv, t.clone(), r), t, r)))
        };
        let str_of = |b: &mut Self, v: Option<(Operand, Ty, Repr)>| -> R<Operand> {
            match v {
                Some((o, t, r)) => b.to_string_op(o, &t, r, Span::default()),
                None => Ok(Operand::Const(Const::Str(b.intern("")))),
            }
        };
        let name = read(self, "name")?;
        let name = str_of(self, name)?;
        let message = read(self, "message")?;
        let message = str_of(self, message)?;
        let js_name = self.class_js_name(class);
        let constructor = Operand::Const(Const::Str(self.intern(&js_name)));
        let own: Vec<crate::infer::Field> = info.fields.iter()
            .filter(|f| !f.name.starts_with('#') && !info.hidden.contains(&f.name) && f.name != "errors")
            .cloned()
            .collect();
        let errors = info.fields.iter().any(|f| f.name == "errors") && crate::infer::Infer::derives_from(self.a, class, "AggregateError");
        let cause = read(self, "cause")?;
        // A stack the program wrote is what node prints of the error, and the
        // frames it shares with its cause's are what node leaves out, so the
        // header is handed both where a program writes stacks at all.
        let (stack, repeats) = match read(self, "stack")? {
            Some((stack, _, _)) => {
                let cause = match &cause {
                    Some((c, t, r)) => {
                        let (rv, t, r) = self.convert(RValue::Use(c.clone()), t.clone(), *r, &Ty::Unknown, Repr::F64);
                        self.materialise(rv, t, r)
                    }
                    None => Operand::Const(Const::Undef),
                };
                (stack, cause)
            }
            None => (Operand::Const(Const::Undef), Operand::Const(Const::Undef)),
        };
        let header = self.rt_call("ts_error_inspect_header", vec![name, message, constructor, stack, repeats], Ty::Str, Repr::F64);
        let header = self.materialise(header, Ty::Str, Repr::F64);
        // With nothing after it, the header is all of it, at any depth.
        let absent = match &cause {
            Some((c, _, _)) => self.into_temp(RValue::Binary(BinOp::Eq, c.clone(), Operand::Const(Const::Undef)), Ty::Bool, Repr::Int),
            None => Operand::Const(Const::Bool(true)),
        };
        let join = self.fresh();
        if own.is_empty() && !errors {
            let (bare, full) = (self.fresh(), self.fresh());
            self.terminate(Term::If { cond: absent.clone(), then: bare, else_: full });
            self.start(bare);
            let rv = self.rt_call("ts_ins_word", vec![header.clone()], Ty::Void, Repr::Int);
            self.emit(StmtKind::Eval(rv));
            self.terminate(Term::Goto(join));
            self.start(full);
        }
        self.ins_deep_word(&format!("[{js_name}]"));
        let rv = self.rt_call("ts_ins_begin", vec![Operand::Const(Const::Int(0))], Ty::Void, Repr::Int);
        self.emit(StmtKind::Eval(rv));
        let rv = self.rt_call("ts_ins_stack", vec![header], Ty::Void, Repr::Int);
        self.emit(StmtKind::Eval(rv));
        // An error has only the properties something attached, where a
        // class's field is its own property however it was left.
        for field in &own {
            let sparse = self.a.attached_error_property(class, &field.name);
            let value = read(self, &field.name)?;
            let skip = match (&value, sparse) {
                (Some((v, t, r)), true) => {
                    let (boxed, bt, br) = self.convert(RValue::Use(v.clone()), t.clone(), *r, &Ty::Unknown, Repr::F64);
                    let boxed = self.materialise(boxed, bt, br);
                    let absent = self.into_temp(RValue::Binary(BinOp::Eq, boxed, Operand::Const(Const::Undef)), Ty::Bool, Repr::Int);
                    let (gone, here) = (self.fresh(), self.fresh());
                    self.terminate(Term::If { cond: absent, then: gone, else_: here });
                    self.start(here);
                    Some(gone)
                }
                _ => None,
            };
            let key = self.intern(&field.name);
            let rv = self.rt_call("ts_ins_key", vec![Operand::Const(Const::Str(key))], Ty::Void, Repr::Int);
            self.emit(StmtKind::Eval(rv));
            if let Some((v, t, r)) = value {
                self.ins_one(v, &t, r)?;
            }
            if let Some(gone) = skip {
                self.terminate(Term::Goto(gone));
                self.start(gone);
            }
        }
        if let Some((c, t, r)) = cause {
            let (yes, no) = (self.fresh(), self.fresh());
            self.terminate(Term::If { cond: absent, then: no, else_: yes });
            self.start(yes);
            let key = self.intern("cause");
            let rv = self.rt_call("ts_ins_hidden_key", vec![Operand::Const(Const::Str(key))], Ty::Void, Repr::Int);
            self.emit(StmtKind::Eval(rv));
            self.ins_one(c, &t, r)?;
            self.terminate(Term::Goto(no));
            self.start(no);
        }
        if errors && let Some((v, t, r)) = read(self, "errors")? {
            let key = self.intern("errors");
            let rv = self.rt_call("ts_ins_hidden_key", vec![Operand::Const(Const::Str(key))], Ty::Void, Repr::Int);
            self.emit(StmtKind::Eval(rv));
            self.ins_one(v, &t, r)?;
        }
        let rv = self.rt_call("ts_ins_end", vec![], Ty::Void, Repr::Int);
        self.emit(StmtKind::Eval(rv));
        self.terminate(Term::Goto(join));
        self.start(join);
        Ok(())
    }

    /// An instance printed by a call to its class's own walk. Written out
    /// where it is printed, the walk of an `Error`, with its stack, its
    /// cause and the properties after them, was the whole of it again at
    /// every `console.log`, and once more for each class under it where
    /// the value may be any of them.
    fn ins_class_called(&mut self, value: Operand, class: &str) -> R<()> {
        self.ins_called(value, class, false)
    }

    /// The same for the class a value is known to be.
    fn ins_instance_called(&mut self, value: Operand, class: &str) -> R<()> {
        self.ins_called(value, class, true)
    }

    /// A value made of others printed by the one function that prints its
    /// type at this depth.
    fn ins_value_called(&mut self, value: Operand, ty: &Ty) -> R<()> {
        let key = ty.clone();
        let name = if let Some(name) = self.value_inspectors.get(&key) { name.clone() } else {
            let name = format!("ts.inspect.value.{}", self.value_inspectors.len());
            self.value_inspectors.insert(key, name.clone());
            let saved = self.swap_out();
            self.body = Body::new(name.clone(), (Ty::Void, Repr::Int));
            self.body.small = true;
            let input = self.body.new_local(ty.clone(), Repr::F64, None);
            self.body.params.push(input);
            let entry = self.fresh();
            self.start_entry(entry);
            let outer = self.value_inspecting.replace(ty.clone());
            let built = self.ins_one(Operand::Copy(Place::Local(input)), ty, Repr::F64);
            self.value_inspecting = outer;
            self.terminate(Term::Return(None));
            let body = std::mem::replace(&mut self.body, Body::new(String::new(), (Ty::Void, Repr::Int)));
            self.swap_in(saved);
            built?;
            self.extra.push(body);
            name
        };
        self.emit(StmtKind::Eval(RValue::Call { func: Callee::Static(name), args: vec![value] }));
        Ok(())
    }

    /// A layout's value printed by the one function that prints it at this
    /// depth, whichever wider layout it was made at.
    fn ins_layout_called(&mut self, value: Operand, shape: u32) -> R<()> {
        let name = self.layout_inspector(shape)?;
        self.emit(StmtKind::Eval(RValue::Call { func: Callee::Static(name), args: vec![value] }));
        Ok(())
    }

    /// The function that prints a single layout's own fields without
    /// dispatching over widened layouts.
    fn layout_own_inspector(&mut self, shape: u32) -> R<String> {
        if let Some(name) = self.layout_own_inspectors.get(&shape) {
            return Ok(name.clone());
        }
        let name = format!("ts.inspect.own_layout.{shape}");
        self.layout_own_inspectors.insert(shape, name.clone());
        let saved = self.swap_out();
        let saved_unwind_entry = std::mem::take(&mut self.unwind_entry);
        self.body = Body::new(name.clone(), (Ty::Void, Repr::Int));
        self.body.small = true;
        let input = self.body.new_local(Ty::Shape(shape), Repr::F64, None);
        self.body.params.push(input);
        let entry = self.fresh();
        self.start_entry(entry);
        let value = Operand::Copy(Place::Local(input));
        let built = self.ins_layout(&value, shape);
        self.terminate(Term::Return(None));
        let body = std::mem::replace(&mut self.body, Body::new(String::new(), (Ty::Void, Repr::Int)));
        self.unwind_entry = saved_unwind_entry;
        self.swap_in(saved);
        if let Err(e) = built {
            self.layout_own_inspectors.remove(&shape);
            return Err(e);
        }
        self.extra.push(body);
        Ok(name)
    }

    /// The function that prints a layout's value, written the first time it
    /// is asked for: what a `String` object's record is printed by, from the
    /// runtime's inspector, as well as every print of the layout here.
    pub(in crate::build) fn layout_inspector(&mut self, shape: u32) -> R<String> {
        let has_wider = self
            .a
            .widened
            .get(&shape)
            .is_some_and(|w| w.iter().any(|&id| id != shape && matches!(self.a.shape_ty(id), Ty::Shape(_))));
        if !has_wider {
            return self.layout_own_inspector(shape);
        }
        let key = shape;
        let name = if let Some(name) = self.layout_inspectors.get(&key) { name.clone() } else {
            let name = format!("ts.inspect.layout.{}", self.layout_inspectors.len());
            self.layout_inspectors.insert(key, name.clone());
            let saved = self.swap_out();
            let saved_unwind_entry = std::mem::take(&mut self.unwind_entry);
            self.body = Body::new(name.clone(), (Ty::Void, Repr::Int));
            self.body.small = true;
            let input = self.body.new_local(Ty::Shape(shape), Repr::F64, None);
            self.body.params.push(input);
            let entry = self.fresh();
            self.start_entry(entry);
            let value = Operand::Copy(Place::Local(input));
            let built = self.each_widened(&value, shape, |b, value, layout| {
                let own = b.layout_own_inspector(layout)?;
                let call = b.user_call(own, vec![value], Ty::Void, Repr::Int);
                b.emit(StmtKind::Eval(call));
                Ok(())
            });
            self.terminate(Term::Return(None));
            let body = std::mem::replace(&mut self.body, Body::new(String::new(), (Ty::Void, Repr::Int)));
            self.unwind_entry = saved_unwind_entry;
            self.swap_in(saved);
            if let Err(e) = built {
                self.layout_inspectors.remove(&key);
                return Err(e);
            }
            self.extra.push(body);
            name
        };
        Ok(name)
    }

    fn ins_called(&mut self, value: Operand, class: &str, own: bool) -> R<()> {
        let key = (class.to_string(), own);
        let name = if let Some(name) = self.class_inspectors.get(&key) { name.clone() } else {
            let name = format!("ts.inspect.class.{}", self.class_inspectors.len());
            self.class_inspectors.insert(key, name.clone());
            let saved = self.swap_out();
            self.body = Body::new(name.clone(), (Ty::Void, Repr::Int));
            self.body.small = true;
            self.body.requires_class = Some(class.to_string());
            let input = self.body.new_local(Ty::Class(class.to_string()), Repr::F64, None);
            self.body.params.push(input);
            let entry = self.fresh();
            self.start_entry(entry);
            let value = Operand::Copy(Place::Local(input));
            let built = if own { self.ins_instance(value, class) } else { self.ins_class(value, class) };
            self.terminate(Term::Return(None));
            let body = std::mem::replace(&mut self.body, Body::new(String::new(), (Ty::Void, Repr::Int)));
            self.swap_in(saved);
            built?;
            self.extra.push(body);
            name
        };
        self.emit(StmtKind::Eval(RValue::Call { func: Callee::Static(name), args: vec![value] }));
        Ok(())
    }

    fn inspect_described(&mut self, value: Operand, _source: &Ty, nested: bool) -> R<()> {
        // What the walk reads off the word is the box, whatever tag it is
        // under, so every tagged type shares the walk. Nothing a box holds
        // prints without a frame, so `console.log` of one is the nested walk
        // taken as a string.
        let name = if let Some(name) = &self.described_inspector {
            name.clone()
        } else {
            let name = "ts.inspect.described".to_string();
            self.described_inspector = Some(name.clone());
            if self.defer_witnesses {
                self.defer_helper(crate::build::DeferredHelper::InspectDescribed {
                    name: name.clone(),
                });
            } else {
                match self.build_inspect_described_body(&name) {
                    Ok(body) => self.extra.push(body),
                    Err(e) => {
                        self.described_inspector = None;
                        return Err(e);
                    }
                }
            }
            name
        };
        self.emit(StmtKind::Eval(RValue::Call { func: Callee::Static(name), args: vec![value] }));
        if !nested {
            let built = self.rt_call("ts_ins_take", vec![], Ty::Str, Repr::F64);
            let text = self.materialise(built, Ty::Str, Repr::F64);
            let rv = self.rt_call("ts_log_str", vec![text], Ty::Void, Repr::Int);
            self.emit(StmtKind::Eval(rv));
        }
        Ok(())
    }

    /// The function that prints any function value, emitted once and called
    /// from every `Ty::Fn(_)` inspection site.
    fn inspect_fn_helper(&mut self) -> R<String> {
        if let Some(name) = &self.inspect_fn_helper {
            return Ok(name.clone());
        }
        let name = "ts.inspect.fn".to_string();
        self.inspect_fn_helper = Some(name.clone());
        let saved = self.swap_out();
        let saved_unwind_entry = std::mem::take(&mut self.unwind_entry);
        let saved_ins_joins = std::mem::take(&mut self.ins_joins);
        self.body = Body::new(name.clone(), (Ty::Void, Repr::Int));
        self.body.small = true;
        let any_fn = Ty::Fn(Arc::new(crate::ty::FnTy::any_fn()));
        let input = self.body.new_local(any_fn, Repr::F64, None);
        self.body.params.push(input);
        let entry = self.fresh();
        self.start_entry(entry);
        let built = self.ins_closing(|b| b.ins_function(Operand::Copy(Place::Local(input))));
        self.terminate(Term::Return(None));
        let body = std::mem::replace(&mut self.body, Body::new(String::new(), (Ty::Void, Repr::Int)));
        self.ins_joins = saved_ins_joins;
        self.unwind_entry = saved_unwind_entry;
        self.swap_in(saved);
        if let Err(e) = built {
            self.inspect_fn_helper = None;
            return Err(e);
        }
        self.extra.push(body);
        Ok(name)
    }

    pub(in crate::build) fn build_inspect_described_body(&mut self, name: &str) -> R<Body> {
        let saved = self.swap_out();
        let saved_unwind_entry = std::mem::take(&mut self.unwind_entry);
        let saved_ins_joins = std::mem::take(&mut self.ins_joins);
        self.body = Body::new(name.to_string(), (Ty::Void, Repr::Int));
        self.body.small = true;
        let input = self.body.new_local(Ty::Unknown, Repr::F64, None);
        self.body.params.push(input);
        let entry = self.fresh();
        self.start_entry(entry);
        let built = self.inspect_described_body(Operand::Copy(Place::Local(input)));
        self.terminate(Term::Return(None));
        let body = std::mem::replace(&mut self.body, Body::new(String::new(), (Ty::Void, Repr::Int)));
        self.ins_joins = saved_ins_joins;
        self.unwind_entry = saved_unwind_entry;
        self.swap_in(saved);
        built?;
        Ok(body)
    }

    fn inspect_described_body(&mut self, value: Operand) -> R<()> {
        let join = self.fresh();
        let default = self.fresh();
        // What a box holds is printed as the type it went in as, which for a
        // class is then its own class's walk: a thrown `TypeError` caught as
        // `unknown` prints as one, and a function as `[Function: f]`.
        // All `Ty::Fn(_)` types share one switch target calling `ts.inspect.fn`
        // (matching on `DescId`, independent of the caller sum's tag bits).
        let id = self.into_temp(RValue::DescId(value.clone()), Ty::Num, Repr::Int);
        let matched: Vec<(usize, Ty)> = self
            .described_ids_slice()
            .iter()
            .enumerate()
            .filter(|(_, ty)| self.desc_allowed(ty) && inspectable(self.a, ty, 8))
            .map(|(i, ty)| (i, ty.clone()))
            .collect();
        let mut arms: Vec<(Const, BlockId)> = Vec::new();
        let mut plan: Vec<(BlockId, Ty)> = Vec::new();
        let mut fn_block: Option<BlockId> = None;
        for (i, ty) in matched {
            if matches!(ty, Ty::Fn(_)) {
                let b = *fn_block.get_or_insert_with(|| self.fresh());
                arms.push((Const::Int(i as i64), b));
            } else {
                let b = self.fresh();
                arms.push((Const::Int(i as i64), b));
                plan.push((b, ty));
            }
        }
        self.terminate(Term::Switch { scrutinee: id, arms, default });
        if let Some(b) = fn_block {
            self.start(b);
            let any_fn = Ty::Fn(Arc::new(crate::ty::FnTy::any_fn()));
            let raw = RValue::SumGet { value: value.clone(), ty: any_fn.clone(), slot: crate::ty::SumSlot::Desc };
            let raw = self.into_temp(raw, any_fn, Repr::F64);
            let helper = self.inspect_fn_helper()?;
            self.emit(StmtKind::Eval(RValue::Call { func: Callee::Static(helper), args: vec![raw] }));
            self.terminate(Term::Goto(join));
        }
        for (b, ty) in plan {
            self.start(b);
            let raw = RValue::SumGet { value: value.clone(), ty: ty.clone(), slot: crate::ty::SumSlot::Desc };
            let raw = self.into_temp(raw, ty.clone(), Repr::F64);
            self.ins_one(raw, &ty, Repr::F64)?;
            self.terminate(Term::Goto(join));
        }
        self.start(default);
        let refuse = self.rt_call("ts_unknown_opaque", vec![], Ty::Void, Repr::Int);
        self.emit(StmtKind::Eval(refuse));
        self.terminate(Term::Goto(join));
        self.start(join);
        Ok(())
    }

    /// `Map(2)` and `Set(3)`, whose count is only known at run time.
    fn ins_sized_base(&mut self, recv: Operand, name: &str) -> R<()> {
        let n = self.rt_call("ts_map_size", vec![recv], Ty::Num, Repr::F64);
        let no = self.materialise(n, Ty::Num, Repr::F64);
        // A double, because that is what `ts_map_size` answers. An array's
        // length is an `i64`, and telling `ins_named_base` the wrong one of
        // the two put `sitofp i64` in front of a double: `console.log` of any
        // `Map` or `Set` emitted IR the assembler refused, so no program could
        // print one at all.
        self.ins_named_base(name, no, Repr::F64)
    }

    /// The `Name(count)` a container writes before its brackets, where the
    /// count is already in hand. A map has to be asked for its size and an
    /// array's length is a field, so the two differ only in where the number
    /// comes from.
    fn ins_named_base(&mut self, name: &str, len: Operand, repr: Repr) -> R<()> {
        let i = self.intern(name);
        let no = self.coerce(len, Ty::Num, repr, Repr::F64);
        let rv = self.rt_call(
            "ts_ins_base",
            vec![Operand::Const(Const::Str(i)), no],
            Ty::Void,
            Repr::Int,
        );
        self.emit(StmtKind::Eval(rv));
        Ok(())
    }

    /// One of the dense snapshots a map keeps, as an array to walk.
    fn ins_snapshot(
        &mut self,
        recv: Operand,
        helper: &'static str,
        elem: &Ty,
    ) -> R<Option<LocalId>> {
        self.runtime_array(elem, "printing", Span::default())?;
        let ty = Ty::Array(Arc::new(elem.clone()));
        let rv = self.rt_call(helper, vec![recv], ty.clone(), Repr::F64);
        let arr = self.materialise(rv, ty, Repr::F64);
        Ok(arr.local())
    }

    /// The entries of a map or a set. With a value array the entries are
    /// `key => value`; without one they are the elements themselves.
    fn ins_pairs(
        &mut self,
        keys: Option<LocalId>,
        values: Option<LocalId>,
        kt: &Ty,
        kr: Repr,
        vt: &Ty,
        vr: Repr,
        as_property: bool,
    ) -> R<()> {
        let Some(kbase) = keys else {
            return err(self.file, Span::default(), "this map cannot be printed yet");
        };
        let len = self.into_temp(
            RValue::Len(Operand::Copy(Place::Local(kbase))),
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
                base: kbase,
                index: Box::new(Operand::Copy(Place::Local(idx))),
            }),
            kt.clone(),
            kr,
        );
        // A record's key is a property name, so it is written the way an
        // object's is: bare when it is an identifier and quoted when it is
        // not, with no arrow after it. A map's is a value and prints as one.
        if as_property {
            let rv = self.rt_call("ts_ins_key", vec![kv], Ty::Void, Repr::Int);
            self.emit(StmtKind::Eval(rv));
        } else {
            self.ins_one(kv, kt, kr)?;
        }
        if let Some(vbase) = values {
            if !as_property {
                let arrow = self.rt_call("ts_ins_arrow", vec![], Ty::Void, Repr::Int);
                self.emit(StmtKind::Eval(arrow));
            }
            let vv = self.into_temp(
                RValue::Load(Place::Index {
                    base: vbase,
                    index: Box::new(Operand::Copy(Place::Local(idx))),
                }),
                vt.clone(),
                vr,
            );
            self.ins_one(vv, vt, vr)?;
        }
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

    /// Every `console` member, reached the same way whether the call came from
    /// the global or from an import of `node:console`. The two are the same
    /// object in node and the same table here, so they run the same code.
    pub(in crate::build) fn console_member(
        &mut self,
        prop: &str,
        c: &'a CallExpression<'a>,
        span: Span,
    ) -> R<(RValue, Ty, Repr)> {
                        // `debug` is `log` under another name and `dir`
                        // prints one value, which is the same walk with the
                        // argument list cut to its first.
        // `dirxml` is `log` under a fifth name. The inspector protocol is what
        // it means in a browser and node has none to attach to, so node's own
        // answer is to forward: `console.dirxml({ a: 1 }, [1, 2])` writes what
        // `console.log` writes, byte for byte.
        if matches!(prop, "log" | "error" | "warn" | "info" | "debug" | "dirxml") {
                            return self.console_log(c, prop == "error" || prop == "warn");
                        }
        if prop == "dir" {
                            return self.console_dir(c);
                        }
                        // The arguments print first and the indent moves after,
                        // so the label of a group is not itself indented by it.
        if prop == "group" || prop == "groupCollapsed" {
                            if !c.arguments.is_empty() {
                                self.console_log(c, false)?;
                            }
                            let rv =
                                self.rt_call("ts_console_group", vec![], Ty::Void, Repr::Int);
                            self.emit(StmtKind::Eval(rv));
                            return Ok((
                                RValue::Use(Operand::Const(Const::Undef)),
                                Ty::Void,
                                Repr::Int,
                            ));
                        }
        if prop == "assert" {
            return self.console_assert(c);
        }
        if prop == "trace" {
            return self.console_trace(c);
        }
        if prop == "timeLog" {
            let passed = Self::written_args(c, None);
            return self.console_time_log_passed(&passed, c.span);
        }
        if prop == "table" {
            return self.console_table(c);
        }
        // Everything else `console` has is a line of table.
        let entry = crate::api::find("console", prop).expect("checked by the caller");
        let crate::api::Lower::Rt(helper, spec) = entry.lower else {
            return err(
                self.file,
                span,
                format!("`console.{prop}` is declared but not implemented yet"),
            );
        };
        let Some(rt) = crate::rt::find(helper) else {
            return err(self.file, span, format!("the runtime has no `{helper}`"));
        };
        let sig = entry.sig(&Ty::Void);
        let given = c.arguments.len();
        let supplied = self.args_as(c, &sig.params, &vec![Repr::F64; sig.params.len()])?;
        let what = ("console", prop);
        let args = self.table_args(spec, &supplied, given, None, None, c.span, what, &sig.ret)?;
        let rv = self.rt_call(rt.name, args, Ty::Void, Repr::Int);
        self.emit(StmtKind::Eval(rv));
        Ok((RValue::Use(Operand::Const(Const::Undef)), Ty::Void, Repr::Int))
    }

    /// `console.table(rows)`.
    ///
    /// node walks every row to find the union of their keys. Where the rows
    /// are not objects their type says the header, one `Values` column or a
    /// map's `Key` and `Values`; rows of a layout hand each cell over under its
    /// property's name, and the runtime keeps the names in the order met.
    fn console_table(&mut self, c: &'a CallExpression<'a>) -> R<(RValue, Ty, Repr)> {
        if c.arguments.len() > 1 && !self.graph.unit(self.file).program.source_type.is_javascript() {
            return err(
                self.file,
                c.span,
                "`console.table` with a column list is not supported yet; the columns come from the type of the rows",
            );
        }
        let Some(e) = c.arguments.first().and_then(|a| a.as_expression()) else {
            return err(self.file, c.span, "`console.table` needs a value");
        };
        let (rv, ty, repr) = self.expr(e)?;
        let o = self.materialise(rv, ty.clone(), repr);
        self.console_table_val(o, ty, repr, c.span)
    }

    fn console_table_val(
        &mut self,
        o: Operand,
        ty: Ty,
        repr: Repr,
        span: Span,
    ) -> R<(RValue, Ty, Repr)> {
        // Anything that is not a collection prints as `console.log` prints it,
        // which is what node does before it looks at any keys.
        let inner = ty.inner().clone();
        if !matches!(inner, Ty::Array(_) | Ty::Map(..) | Ty::Set(_)) {
            let rvb = self.rt_call("ts_log_begin", vec![], Ty::Void, Repr::Int);
            self.emit(StmtKind::Eval(rvb));
            self.log_one(o, &ty, repr)?;
            let rve = self.rt_call("ts_log_end", vec![], Ty::Void, Repr::Int);
            self.emit(StmtKind::Eval(rve));
            return Ok((RValue::Use(Operand::Const(Const::Undef)), Ty::Void, Repr::Int));
        }

        let begin = self.rt_call("ts_table_begin", vec![], Ty::Void, Repr::Int);
        self.emit(StmtKind::Eval(begin));
        let col = |b: &mut Self, name: &str| {
            let i = b.intern(name);
            let rv = b.rt_call(
                "ts_table_col",
                vec![Operand::Const(Const::Str(i))],
                Ty::Void,
                Repr::Int,
            );
            b.emit(StmtKind::Eval(rv));
        };
        // An iterated collection numbers its rows differently from an indexed
        // one, and says so in the header.
        let indexed = matches!(inner, Ty::Array(_));
        col(self, if indexed { "(index)" } else { "(iteration index)" });

        // What each row contributes past the index.
        enum Row {
            Fields(u32),
            Value,
            Pair,
        }
        let plan = match &inner {
            Ty::Array(elem) => match elem.inner() {
                // The columns are the rows' properties in the order they are
                // first met, which two rows of one layout may answer
                // differently, so each cell goes to the runtime by name.
                Ty::Shape(sh) => Row::Fields(*sh),
                _ => Row::Value,
            },
            Ty::Map(..) => Row::Pair,
            _ => Row::Value,
        };

        // A cell is inspected with no line-break budget, which is node's
        // `breakLength: Infinity` for this call and what keeps a row one line.
        let flat = |b: &mut Self, on: bool| {
            let rv = b.rt_call(
                "ts_ins_flat",
                vec![Operand::Const(Const::Bool(on))],
                Ty::Void,
                Repr::Int,
            );
            b.emit(StmtKind::Eval(rv));
        };
        flat(self, true);

        // The values to walk: an array is itself, and a map or set is the dense
        // snapshot iterating one takes.
        let (kbase, vbase, kt, vt) = match &inner {
            Ty::Array(elem) => {
                let et = (**elem).clone();
                (o.local(), None, et.clone(), et)
            }
            Ty::Map(k, v) => {
                let (kt, vt) = ((**k).clone(), (**v).clone());
                let ka = self.ins_snapshot(o.clone(), "ts_map_keys", &kt)?;
                let va = self.ins_snapshot(o, "ts_map_values", &vt)?;
                (ka, va, kt, vt)
            }
            Ty::Set(elem) => {
                let et = (**elem).clone();
                let ea = self.ins_snapshot(o, "ts_map_keys", &et)?;
                (ea, None, et.clone(), et)
            }
            _ => unreachable!(),
        };
        let Some(base) = kbase else {
            return err(self.file, span, "this collection cannot be tabulated yet");
        };
        let kr = self.a.elem_repr(&kt);
        let vr = self.a.elem_repr(&vt);

        let len = self.into_temp(
            RValue::Len(Operand::Copy(Place::Local(base))),
            Ty::Num,
            Repr::Int,
        );
        // node derives the columns from the rows, so an empty collection has
        // none past the index: `console.table([])` is one column wide.
        let any = self.into_temp(
            RValue::Binary(BinOp::Gt, len.clone(), Operand::Const(Const::Int(0))),
            Ty::Bool,
            Repr::Int,
        );
        let with_cols = self.fresh();
        let after_cols = self.fresh();
        self.terminate(Term::If { cond: any, then: with_cols, else_: after_cols });
        self.start(with_cols);
        match &plan {
            Row::Fields(_) => {}
            Row::Value => col(self, "Values"),
            Row::Pair => {
                col(self, "Key");
                col(self, "Values");
            }
        }
        self.terminate(Term::Goto(after_cols));
        self.start(after_cols);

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
        let rowc = self.rt_call("ts_table_row", vec![], Ty::Void, Repr::Int);
        self.emit(StmtKind::Eval(rowc));
        let ic = self.rt_call(
            "ts_table_index",
            vec![Operand::Copy(Place::Local(idx))],
            Ty::Void,
            Repr::Int,
        );
        self.emit(StmtKind::Eval(ic));

        let elem = self.into_temp(
            RValue::Load(Place::Index {
                base,
                index: Box::new(Operand::Copy(Place::Local(idx))),
            }),
            kt.clone(),
            kr,
        );
        match &plan {
            Row::Fields(sh) => {
                let (sh, shape) = (*sh, self.a.shapes[*sh as usize].clone());
                let Some(eb) = elem.local() else {
                    return err(self.file, span, "this row cannot be tabulated yet");
                };
                let owner = FieldOwner::Shape(sh);
                self.each_key_order(eb, sh, |b, entry| {
                    let keys = match entry {
                        Entry::Declared(keys, _) => keys,
                        Entry::Other { key, value } => {
                            b.ins_cell(value, &Ty::Unknown, Repr::F64)?;
                            let built = b.rt_call("ts_ins_take", vec![], Ty::Str, Repr::F64);
                            let cell = b.materialise(built, Ty::Str, Repr::F64);
                            let rv = b.rt_call("ts_table_named", vec![key, cell], Ty::Void, Repr::Int);
                            b.emit(StmtKind::Eval(rv));
                            return Ok(());
                        }
                    };
                    for name in keys {
                        let Some((i, f)) = shape.field(name) else { continue };
                        let (fty, frepr) = (f.ty.clone(), f.repr);
                        let join = b.is_present(eb, &owner, i as u32).map(|cond| {
                            let (there, join) = (b.fresh(), b.fresh());
                            b.terminate(Term::If { cond, then: there, else_: join });
                            b.start(there);
                            join
                        });
                        let fv = b.into_temp(
                            RValue::Load(Place::Field { base: eb, index: i as u32, owner: owner.clone() }),
                            fty.clone(),
                            frepr,
                        );
                        b.ins_cell(fv, &fty, frepr)?;
                        let built = b.rt_call("ts_ins_take", vec![], Ty::Str, Repr::F64);
                        let sv = b.materialise(built, Ty::Str, Repr::F64);
                        let key = Operand::Const(Const::Str(b.intern(name)));
                        let rv = b.rt_call("ts_table_named", vec![key, sv], Ty::Void, Repr::Int);
                        b.emit(StmtKind::Eval(rv));
                        if let Some(join) = join {
                            b.terminate(Term::Goto(join));
                            b.start(join);
                        }
                    }
                    Ok(())
                })?;
            }
            Row::Value => self.table_cell(elem, &kt, kr)?,
            Row::Pair => {
                self.table_cell(elem, &kt, kr)?;
                let Some(vb) = vbase else {
                    return err(self.file, span, "this map cannot be tabulated yet");
                };
                let vv = self.into_temp(
                    RValue::Load(Place::Index {
                        base: vb,
                        index: Box::new(Operand::Copy(Place::Local(idx))),
                    }),
                    vt.clone(),
                    vr,
                );
                self.table_cell(vv, &vt, vr)?;
            }
        }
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
        flat(self, false);
        let built = self.rt_call("ts_table_end", vec![], Ty::Str, Repr::F64);
        let sv = self.materialise(built, Ty::Str, Repr::F64);
        let rvb = self.rt_call("ts_log_begin", vec![], Ty::Void, Repr::Int);
        self.emit(StmtKind::Eval(rvb));
        let rv = self.rt_call("ts_log_str", vec![sv], Ty::Void, Repr::Int);
        self.emit(StmtKind::Eval(rv));
        let rve = self.rt_call("ts_log_end", vec![], Ty::Void, Repr::Int);
        self.emit(StmtKind::Eval(rve));
        Ok((RValue::Use(Operand::Const(Const::Undef)), Ty::Void, Repr::Int))
    }

    /// A table's cell, which node inspects at `depth: 0`.
    fn ins_cell(&mut self, o: Operand, ty: &Ty, repr: Repr) -> R<()> {
        self.ins_at_depth(0, |b| b.ins_one(o, ty, repr))
    }

    /// Whether `showHidden` is on for the value being printed, which the
    /// runtime holds for as long as `%o` takes to print it.
    fn ins_showing_hidden(&mut self) -> Operand {
        let shown = self.rt_call("ts_ins_hidden", vec![], Ty::Bool, Repr::Int);
        self.into_temp(shown, Ty::Bool, Repr::Int)
    }

    /// Starts the arm `showHidden` takes, handing back the other one for
    /// `ins_otherwise`.
    fn ins_if_hidden(&mut self) -> BlockId {
        let cond = self.ins_showing_hidden();
        let (shown, plain) = (self.fresh(), self.fresh());
        self.terminate(Term::If { cond, then: shown, else_: plain });
        self.start(shown);
        plain
    }

    /// Ends the `showHidden` arm and starts the other, answering where both
    /// meet.
    fn ins_otherwise(&mut self, plain: BlockId) -> BlockId {
        let after = self.fresh();
        self.terminate(Term::Goto(after));
        self.start(plain);
        after
    }

    /// One value inspected at a `depth` other than `console.log`'s, which the
    /// runtime holds for as long as the value takes to print.
    fn ins_at_depth(&mut self, limit: i64, walk: impl FnOnce(&mut Self) -> R<()>) -> R<()> {
        let set = self.rt_call("ts_ins_limit", vec![Operand::Const(Const::Int(limit))], Ty::Num, Repr::Int);
        let was = self.into_temp(set, Ty::Num, Repr::Int);
        let written = walk(self);
        let back = self.rt_call("ts_ins_limit", vec![was], Ty::Num, Repr::Int);
        self.emit(StmtKind::Eval(back));
        written
    }

    /// One cell, inspected at the depth node uses for a table: the value shows
    /// one level and anything inside it is the kind in brackets.
    fn table_cell(&mut self, o: Operand, ty: &Ty, repr: Repr) -> R<()> {
        self.ins_cell(o, ty, repr)?;
        let built = self.rt_call("ts_ins_take", vec![], Ty::Str, Repr::F64);
        let sv = self.materialise(built, Ty::Str, Repr::F64);
        let rv = self.rt_call("ts_table_cell", vec![sv], Ty::Void, Repr::Int);
        self.emit(StmtKind::Eval(rv));
        Ok(())
    }

    /// `console.dir(value)`, which prints one value and ignores the rest.
    ///
    /// Unlike `log` it never treats its first argument as a format string, so
    /// `console.dir("%s")` prints the two characters.
    /// What `util.types` answers for a value of this type.
    ///
    /// Every one is decided here rather than at run time, which is what having
    /// the type ahead of time buys: node reads a hidden class and this reads
    /// the checker. A predicate about something this compiler has no type for
    /// is false, which is the right answer and not a gap: a program cannot
    /// hold a `SharedArrayBuffer` here, so nothing it holds is one.
    pub(in crate::build) fn util_type_is(pred: &str, ty: &Ty) -> bool {
        use crate::ty::Ty as T;
        match pred {
            "isDate" => matches!(ty.inner(), T::Date),
            "isMap" => matches!(ty.inner(), T::Map(..)),
            "isSet" => matches!(ty.inner(), T::Set(_)),
            "isPromise" => matches!(ty.inner(), T::Promise(_)),
            // `isTypedArray` and `isArrayBufferView` are true of every width;
            // `isUint8Array` is true of `Uint8Array` and of node's `Buffer`,
            // which is one at run time.
            "isTypedArray" => matches!(ty.inner(), T::TypedArray(_)),
            "isArrayBufferView" => matches!(ty.inner(), T::TypedArray(_) | T::DataView),
            "isUint8Array" => matches!(
                ty.inner(),
                T::TypedArray(crate::ty::Prim::U8) | T::TypedArray(crate::ty::Prim::U8B)
            ),
            // `Map.keys()` and `Set.values()` both answer this snapshot, and
            // neither of the two questions can tell them apart.
            "isMapIterator" | "isSetIterator" => matches!(ty.inner(), T::Iter(_)),
            "isGeneratorObject" => matches!(ty.inner(), T::Gen(..) | T::AsyncGen(_)),
            // `Ty::Regex` is a pattern written where it is used, which the
            // builder compiles rather than making a value of; `Ty::RegExp` is
            // one held in a variable. Both are a `RegExp` to a program.
            "isRegExp" => matches!(ty.inner(), T::RegExp | T::Regex),
            "isArrayBuffer" | "isAnyArrayBuffer" => matches!(ty.inner(), T::ArrayBuffer),
            "isDataView" => matches!(ty.inner(), T::DataView),
            "isBigInt64Array" => matches!(ty.inner(), T::TypedArray(crate::ty::Prim::I64)),
            "isBigUint64Array" => matches!(ty.inner(), T::TypedArray(crate::ty::Prim::U64)),
            "isInt8Array" => matches!(ty.inner(), T::TypedArray(crate::ty::Prim::I8)),
            "isInt16Array" => matches!(ty.inner(), T::TypedArray(crate::ty::Prim::I16)),
            "isInt32Array" => matches!(ty.inner(), T::TypedArray(crate::ty::Prim::I32)),
            "isUint8ClampedArray" => matches!(ty.inner(), T::TypedArray(crate::ty::Prim::U8C)),
            "isUint16Array" => matches!(ty.inner(), T::TypedArray(crate::ty::Prim::U16)),
            "isUint32Array" => matches!(ty.inner(), T::TypedArray(crate::ty::Prim::U32)),
            "isFloat16Array" => matches!(ty.inner(), T::TypedArray(crate::ty::Prim::F16)),
            "isFloat32Array" => matches!(ty.inner(), T::TypedArray(crate::ty::Prim::F32)),
            "isFloat64Array" => matches!(ty.inner(), T::TypedArray(crate::ty::Prim::F64)),
            // No type here is one of these, so the answer is `false` rather
            // than a question the checker cannot ask.
            "isProxy" | "isWeakMap" | "isWeakSet" => false,
            _ => false,
        }
    }

    /// `util.format` and `util.inspect`, which answer a string rather than
    /// printing one.
    ///
    /// `format` is the console walk with the sink swapped, because that is what
    /// node's console *is*: `console.log` is defined as this plus a write, and
    /// running one over the other is what stops the two disagreeing about how
    /// a value comes out.
    pub(in crate::build) fn util_text(
        &mut self,
        member: &str,
        c: &'a CallExpression<'a>,
    ) -> R<(RValue, Ty, Repr)> {
        let begin = self.rt_call("ts_fmt_begin", vec![], Ty::Void, Repr::Int);
        self.emit(StmtKind::Eval(begin));
        if member == "format" {
            self.console_log(c, false)?;
        } else if member == "formatWithOptions" {
            if let Some(opts) = c.arguments.first().and_then(|a| a.as_expression()) {
                let (rv, t, r) = self.expr(opts)?;
                let _ = self.materialise(rv, t, r);
            }
            let rest = if c.arguments.is_empty() { &[][..] } else { &c.arguments[1..] };
            self.console_log_args(rest, c.span, false)?;
        } else {
            // `inspect` writes one value as it appears inside a container, so
            // a string comes back quoted where `format("%s", s)` would not.
            // The value is the first argument, which a spread may hold, and
            // `undefined` where nothing is there.
            let first = self.logged_values(c)?.into_iter().next();
            let write = |b: &mut Self, o: Operand, t: Ty, r: Repr| -> R<()> {
                b.ins_one(o, &t, r)?;
                let built = b.rt_call("ts_ins_take", vec![], Ty::Str, Repr::F64);
                let sv = b.materialise(built, Ty::Str, Repr::F64);
                let rv = b.rt_call("ts_log_raw", vec![sv], Ty::Void, Repr::Int);
                b.emit(StmtKind::Eval(rv));
                Ok(())
            };
            match first {
                Some(Logged::One(o, t, r)) => write(self, o, t, r)?,
                Some(Logged::Tuple(o, items)) => match items.iter().next().cloned() {
                    Some(t) => {
                        let shape = self.a.tuple_shape[items.as_slice()];
                        let base = o.local().expect("a spread tuple is materialised");
                        let load = RValue::Load(Place::Field { base, owner: FieldOwner::Tuple(shape), index: 0 });
                        let v = self.into_temp(load, t.clone(), Repr::F64);
                        write(self, v, t, Repr::F64)?;
                    }
                    None => write(self, Operand::Const(Const::Undef), Ty::Undef, Repr::F64)?,
                },
                Some(Logged::Each(o, elem)) => {
                    let repr = self.elem_r(&elem);
                    let len = self.into_temp(RValue::Len(o.clone()), Ty::Num, Repr::Int);
                    let some = self.into_temp(RValue::Binary(BinOp::Gt, len, Operand::Const(Const::Int(0))), Ty::Bool, Repr::Int);
                    let (yes, no, join) = (self.fresh(), self.fresh(), self.fresh());
                    self.terminate(Term::If { cond: some, then: yes, else_: no });
                    self.start(yes);
                    let base = o.local().expect("a spread array is materialised");
                    let load = RValue::Load(Place::Index { base, index: Box::new(Operand::Const(Const::Int(0))) });
                    let v = self.into_temp(load, elem.clone(), repr);
                    write(self, v, elem, repr)?;
                    self.terminate(Term::Goto(join));
                    self.start(no);
                    write(self, Operand::Const(Const::Undef), Ty::Undef, Repr::F64)?;
                    self.terminate(Term::Goto(join));
                    self.start(join);
                }
                None => write(self, Operand::Const(Const::Undef), Ty::Undef, Repr::F64)?,
            }
        }
        let out = self.rt_call("ts_fmt_end", vec![], Ty::Str, Repr::F64);
        Ok((out, Ty::Str, Repr::F64))
    }

    /// A `console.log` whose first argument was a format string.
    ///
    /// The substituted pieces make one run of output with no spaces between
    /// them, and whatever arguments the placeholders did not consume follow
    /// separated by spaces, exactly as an ordinary call prints them.
    fn console_format_args(
        &mut self,
        arguments: &'a [Argument<'a>],
        span: Span,
        to_err: bool,
        pieces: &[FmtPiece],
        used: usize,
    ) -> R<(RValue, Ty, Repr)> {
        let begin = if to_err { "ts_err_begin" } else { "ts_log_begin" };
        let end = if to_err { "ts_err_end" } else { "ts_log_end" };
        // The arguments are evaluated before anything is written, which is the
        // order JavaScript uses and what keeps a nested log out of this line.
        let mut vals: Vec<(Operand, Ty, Repr)> = Vec::new();
        for a in &arguments[1..] {
            let Some(e) = a.as_expression() else {
                return err(self.file, span, "spread arguments are not supported yet in the MIR builder");
            };
            let (rv, t, r) = self.expr(e)?;
            let o = self.materialise(rv, t.clone(), r);
            vals.push((o, t, r));
        }
        let rv = self.rt_call(begin, vec![], Ty::Void, Repr::Int);
        self.emit(StmtKind::Eval(rv));

        let mut next = 0usize;
        for p in pieces {
            match p {
                FmtPiece::Text(t) if !t.is_empty() => {
                    let i = self.intern(t);
                    let rv = self.rt_call(
                        "ts_log_raw",
                        vec![Operand::Const(Const::Str(i))],
                        Ty::Void,
                        Repr::Int,
                    );
                    self.emit(StmtKind::Eval(rv));
                }
                FmtPiece::Text(_) => {}
                FmtPiece::Slot(kind) => {
                    let Some((o, t, r)) = vals.get(next).cloned() else { continue };
                    next += 1;
                    self.log_formatted(o, &t, r, kind)?;
                }
            }
        }
        // Whatever the placeholders did not take prints as it would have on
        // its own, which is what makes `console.log("%s", a, b)` two pieces.
        for (o, t, r) in vals.into_iter().skip(used.max(next)) {
            self.log_one(o, &t, r)?;
        }
        let rv = self.rt_call(end, vec![], Ty::Void, Repr::Int);
        self.emit(StmtKind::Eval(rv));
        Ok((RValue::Use(Operand::Const(Const::Undef)), Ty::Void, Repr::Int))
    }

    /// One substituted value, converted the way its placeholder asks.
    ///
    /// Every one of these is decided from the static type, so the conversion
    /// is chosen during compilation rather than by asking the value what it is.
    fn log_formatted(
        &mut self,
        o: Operand,
        ty: &Ty,
        repr: Repr,
        kind: &FmtKind,
    ) -> R<()> {
        match kind {
            // `%c` takes its argument and writes nothing.
            FmtKind::Css => Ok(()),
            FmtKind::Str => {
                // A string goes through unquoted; anything else is inspected,
                // which for a scalar is the same text `log` would write.
                if matches!(ty.inner(), Ty::Str | Ty::StrLit(_) | Ty::StrSet(_)) {
                    let rv = self.rt_call("ts_log_raw", vec![o], Ty::Void, Repr::Int);
                    self.emit(StmtKind::Eval(rv));
                    return Ok(());
                }
                self.log_raw_one(o, ty, repr)
            }
            // `%d` is `Number(value)`, `%i` is `parseInt` of the value's text
            // and `%f` is `parseFloat` of it, whatever the value is, except
            // that `%d` and `%i` write a bigint as itself.
            FmtKind::Num | FmtKind::Int | FmtKind::Float => {
                let span = self.span;
                if matches!(ty, Ty::BigInt) && !matches!(kind, FmtKind::Float) {
                    return self.log_raw_one(o, ty, repr);
                }
                let numeric = matches!(ty, Ty::Num | Ty::NumSet(_));
                let (helper, n) = match kind {
                    // A number's own text is its digits, so `%i` and `%f` of
                    // one parse that text in the runtime rather than here.
                    FmtKind::Int if numeric => {
                        let (rv, t, r) = self.convert(RValue::Use(o), ty.clone(), repr, &Ty::Num, Repr::F64);
                        ("ts_log_raw_int", self.materialise(rv, t, r))
                    }
                    FmtKind::Float if numeric => {
                        let (rv, t, r) = self.convert(RValue::Use(o), ty.clone(), repr, &Ty::Num, Repr::F64);
                        ("ts_log_raw_float", self.materialise(rv, t, r))
                    }
                    FmtKind::Num => match self.to_number_op(o.clone(), ty, repr, Repr::F64, span) {
                        Ok((rv, t, r)) => ("ts_log_raw_num", self.materialise(rv, t, r)),
                        // An object with no numeric form of its own is its
                        // text's, which for one that says nothing is `NaN`.
                        Err(_) => {
                            let n = match self.to_string_op(o, ty, repr, span) {
                                Ok(text) => {
                                    let rv = self.rt_call("ts_str_to_num", vec![text], Ty::Num, Repr::F64);
                                    self.materialise(rv, Ty::Num, Repr::F64)
                                }
                                Err(_) => Operand::Const(Const::F64(f64::NAN.to_bits())),
                            };
                            ("ts_log_raw_num", n)
                        }
                    },
                    _ => {
                        let n = match self.to_string_op(o, ty, repr, span) {
                            Ok(text) => {
                                let rv = if matches!(kind, FmtKind::Int) {
                                    self.rt_call("ts_parse_int", vec![text, Operand::Const(Const::F64(0f64.to_bits()))], Ty::Num, Repr::F64)
                                } else {
                                    self.rt_call("ts_parse_float", vec![text], Ty::Num, Repr::F64)
                                };
                                self.materialise(rv, Ty::Num, Repr::F64)
                            }
                            Err(_) => Operand::Const(Const::F64(f64::NAN.to_bits())),
                        };
                        ("ts_log_raw_num", n)
                    }
                };
                let rv = self.rt_call(helper, vec![n], Ty::Void, Repr::Int);
                self.emit(StmtKind::Eval(rv));
                Ok(())
            }
            FmtKind::Json => {
                // The same writer `JSON.stringify` drives, so `%j` and
                // `JSON.stringify` cannot disagree about a value.
                let num = Operand::Const(Const::F64(0f64.to_bits()));
                let text = Operand::Const(Const::Undef);
                let w = self.rt_call("ts_json_begin", vec![num, text], Ty::Undef, Repr::F64);
                let w = self.into_temp(w, Ty::Undef, Repr::F64);
                let outer = std::mem::replace(&mut self.json_compact, true);
                let written = self.json_write(&w, o, ty, repr, Span::default());
                self.json_compact = outer;
                written?;
                let out = self.rt_call("ts_json_end", vec![w], Ty::Str, Repr::F64);
                let sv = self.materialise(out, Ty::Str, Repr::F64);
                let rv = self.rt_call("ts_log_raw", vec![sv], Ty::Void, Repr::Int);
                self.emit(StmtKind::Eval(rv));
                Ok(())
            }
            FmtKind::Inspect | FmtKind::InspectHidden => {
                if matches!(kind, FmtKind::InspectHidden) {
                    let set = self.rt_call("ts_ins_show_hidden", vec![Operand::Const(Const::Int(1))], Ty::Num, Repr::Int);
                    let was = self.into_temp(set, Ty::Num, Repr::Int);
                    self.ins_at_depth(4, |b| b.ins_one(o, ty, repr))?;
                    let back = self.rt_call("ts_ins_show_hidden", vec![was], Ty::Num, Repr::Int);
                    self.emit(StmtKind::Eval(back));
                } else {
                    self.ins_one(o, ty, repr)?;
                }
                let built = self.rt_call("ts_ins_take", vec![], Ty::Str, Repr::F64);
                let sv = self.materialise(built, Ty::Str, Repr::F64);
                let rv = self.rt_call("ts_log_raw", vec![sv], Ty::Void, Repr::Int);
                self.emit(StmtKind::Eval(rv));
                Ok(())
            }
        }
    }

    /// What `showHidden` adds after an array's elements: its `length`, and for
    /// a typed array the five accessors node lists in its place, the buffer
    /// written with only its own length, as node writes a typed array's.
    fn ins_hidden_entries(&mut self, o: &Operand, prim: Option<crate::ty::Prim>, len: Operand) -> R<()> {
        let key = |b: &mut Self, name: &str| {
            let k = b.intern(name);
            let rv = b.rt_call("ts_ins_hidden_key", vec![Operand::Const(Const::Str(k))], Ty::Void, Repr::Int);
            b.emit(StmtKind::Eval(rv));
        };
        let int = |b: &mut Self, v: Operand| -> R<()> { b.ins_one(v, &Ty::Num, Repr::Int) };
        let Some(p) = prim else {
            key(self, "length");
            return int(self, len);
        };
        let bytes = p.size();
        key(self, "BYTES_PER_ELEMENT");
        int(self, Operand::Const(Const::Int(bytes)))?;
        key(self, "length");
        int(self, len.clone())?;
        key(self, "byteLength");
        let byte_length = self.into_temp(RValue::Binary(BinOp::Mul, len, Operand::Const(Const::Int(bytes))), Ty::Num, Repr::Int);
        int(self, byte_length)?;
        key(self, "byteOffset");
        let offset = self.rt_call("ts_bytes_byte_offset", vec![o.clone()], Ty::Num, Repr::Int);
        let offset = self.into_temp(offset, Ty::Num, Repr::Int);
        int(self, offset)?;
        key(self, "buffer");
        let buffer = self.rt_call("ts_bytes_buffer", vec![o.clone()], Ty::ArrayBuffer, Repr::F64);
        let buffer = self.into_temp(buffer, Ty::ArrayBuffer, Repr::F64);
        let whole = self.rt_call("ts_buffer_byte_length", vec![buffer], Ty::Num, Repr::Int);
        let whole = self.into_temp(whole, Ty::Num, Repr::Int);
        let name = self.intern("ArrayBuffer ");
        let rv = self.rt_call("ts_ins_brace", vec![Operand::Const(Const::Str(name))], Ty::Void, Repr::Int);
        self.emit(StmtKind::Eval(rv));
        let rv = self.rt_call("ts_ins_begin", vec![Operand::Const(Const::Int(0))], Ty::Void, Repr::Int);
        self.emit(StmtKind::Eval(rv));
        key(self, "byteLength");
        int(self, whole)?;
        let rv = self.rt_call("ts_ins_end", vec![], Ty::Void, Repr::Int);
        self.emit(StmtKind::Eval(rv));
        Ok(())
    }

    /// A value written with no separator before it, which is what a
    /// substitution is: `%s` glues to the text either side of it.
    fn log_raw_one(&mut self, o: Operand, ty: &Ty, repr: Repr) -> R<()> {
        // An absent value is its word and a present one is what it holds,
        // which is read out of the option before it is written.
        if matches!(ty.inner(), Ty::Null | Ty::Undef) || *ty == Ty::Void {
            let word = if *ty == Ty::Void { Operand::Const(Const::Str(self.intern("undefined"))) } else { self.nullish_word(o, "null") };
            let rv = self.rt_call("ts_log_raw", vec![word], Ty::Void, Repr::Int);
            self.emit(StmtKind::Eval(rv));
            return Ok(());
        }
        if let Ty::Opt(inner, n) = ty {
            let inner = (**inner).clone();
            let done = self.fresh();
            for (probe, word, wanted) in [(Const::Undef, "undefined", n.undef), (Const::Null, "null", n.null)] {
                if !wanted {
                    continue;
                }
                let cond = self.into_temp(RValue::Binary(BinOp::Eq, o.clone(), Operand::Const(probe)), Ty::Bool, Repr::Int);
                let (yes, next) = (self.fresh(), self.fresh());
                self.terminate(Term::If { cond, then: yes, else_: next });
                self.start(yes);
                let w = Operand::Const(Const::Str(self.intern(word)));
                let rv = self.rt_call("ts_log_raw", vec![w], Ty::Void, Repr::Int);
                self.emit(StmtKind::Eval(rv));
                self.terminate(Term::Goto(done));
                self.start(next);
            }
            let ir = if inner.is_bool() { Repr::Int } else { Repr::F64 };
            let (rv, t, r) = self.convert(RValue::Use(o), ty.clone(), repr, &inner, ir);
            let v = self.materialise(rv, t.clone(), r);
            self.log_raw_one(v, &t, r)?;
            self.terminate(Term::Goto(done));
            self.start(done);
            return Ok(());
        }
        if !Self::is_scalar_log(ty) {
            // `%s` inspects what is not a primitive at `depth: 0`, so what is
            // inside it is its kind in brackets.
            self.ins_at_depth(0, |b| b.ins_one(o, ty, repr))?;
            let built = self.rt_call("ts_ins_take", vec![], Ty::Str, Repr::F64);
            let sv = self.materialise(built, Ty::Str, Repr::F64);
            let rv = self.rt_call("ts_log_raw", vec![sv], Ty::Void, Repr::Int);
            self.emit(StmtKind::Eval(rv));
            return Ok(());
        }
        let helper: &'static str = match (ty.inner(), repr) {
            (Ty::Bool | Ty::BoolLit(_), _) => "ts_log_raw_bool",
            (Ty::Num | Ty::NumSet(_), Repr::Int) => "ts_log_raw_i64",
            (Ty::Num | Ty::NumSet(_), Repr::F64) => "ts_log_raw_num",
            _ => "ts_log_raw",
        };
        let rv = self.rt_call(helper, vec![o], Ty::Void, Repr::Int);
        self.emit(StmtKind::Eval(rv));
        Ok(())
    }

    /// One piece of a format string: literal text, or a placeholder and which
    /// conversion it asks for.
    ///
    /// The plan is made at compile time because the format string is almost
    /// always a literal, and then nothing at run time looks at it: node walks
    /// the string on every call and this walks it once, during compilation.
    fn format_plan(fmt: &str, argc: usize) -> Option<(Vec<FmtPiece>, usize)> {
        if !fmt.contains('%') || argc == 0 {
            return None;
        }
        let b = fmt.as_bytes();
        let mut out: Vec<FmtPiece> = Vec::new();
        let mut last = 0usize;
        let mut used = 0usize;
        let mut i = 0usize;
        // node stops one short of the end: a trailing `%` is not a placeholder.
        while i + 1 < b.len() {
            if b[i] != b'%' {
                i += 1;
                continue;
            }
            let next = b[i + 1];
            if next == b'%' {
                out.push(FmtPiece::Text(fmt[last..=i].to_string()));
                last = i + 2;
                i += 2;
                continue;
            }
            // Once the arguments run out the rest of the string is literal.
            if used + 1 > argc.saturating_sub(1) + 1 || used >= argc {
                i += 1;
                continue;
            }
            let kind = match next {
                b's' => FmtKind::Str,
                b'd' => FmtKind::Num,
                b'i' => FmtKind::Int,
                b'f' => FmtKind::Float,
                b'j' => FmtKind::Json,
                b'o' => FmtKind::InspectHidden,
                b'O' => FmtKind::Inspect,
                b'c' => FmtKind::Css,
                _ => {
                    i += 1;
                    continue;
                }
            };
            if last != i {
                out.push(FmtPiece::Text(fmt[last..i].to_string()));
            }
            out.push(FmtPiece::Slot(kind));
            used += 1;
            last = i + 2;
            i += 2;
        }
        if out.is_empty() {
            return None;
        }
        if last < fmt.len() {
            out.push(FmtPiece::Text(fmt[last..].to_string()));
        }
        Some((out, used))
    }

    fn console_dir(&mut self, c: &'a CallExpression<'a>) -> R<(RValue, Ty, Repr)> {
        let rv = self.rt_call("ts_log_begin", vec![], Ty::Void, Repr::Int);
        self.emit(StmtKind::Eval(rv));
        if let Some(e) = c.arguments.first().and_then(|a| a.as_expression()) {
            let (rv, t, r) = self.expr(e)?;
            let o = self.materialise(rv, t.clone(), r);
            // `dir` quotes a bare string, which is where it differs from `log`
            // handing the same string straight through.
            self.ins_one(o, &t, r)?;
            let built = self.rt_call("ts_ins_take", vec![], Ty::Str, Repr::F64);
            let sv = self.materialise(built, Ty::Str, Repr::F64);
            let rv = self.rt_call("ts_log_str", vec![sv], Ty::Void, Repr::Int);
            self.emit(StmtKind::Eval(rv));
        }
        let rv = self.rt_call("ts_log_end", vec![], Ty::Void, Repr::Int);
        self.emit(StmtKind::Eval(rv));
        Ok((RValue::Use(Operand::Const(Const::Undef)), Ty::Void, Repr::Int))
    }

    /// `console.assert(cond, ...rest)`, which prints nothing when the
    /// condition holds and writes node's prefix to stderr when it does not.
    ///
    /// Whether the prefix ends in a colon depends on whether the first of the
    /// remaining arguments is a string, and that is a static question here.
    fn console_assert(&mut self, c: &'a CallExpression<'a>) -> R<(RValue, Ty, Repr)> {
        let Some(cond) = c.arguments.first().and_then(|a| a.as_expression()) else {
            return err(self.file, c.span, "`console.assert` needs a condition");
        };
        let (crv, ct, cr) = self.expr(cond)?;
        let co = self.materialise(crv, ct, cr);
        let fail = self.fresh();
        let done = self.fresh();
        self.terminate(Term::If { cond: co, then: done, else_: fail });
        self.start(fail);

        let rest: Vec<&'a Expression<'a>> =
            c.arguments[1..].iter().filter_map(|a| a.as_expression()).collect();
        let first_is_str = match rest.first() {
            Some(e) => matches!(
                self.node_ty_opt(e.node_id()).as_ref().map(crate::ty::Ty::inner),
                Some(Ty::Str | Ty::StrLit(_) | Ty::StrSet(_))
            ),
            None => false,
        };
        let rv = self.rt_call("ts_err_begin", vec![], Ty::Void, Repr::Int);
        self.emit(StmtKind::Eval(rv));
        let head = if first_is_str { "Assertion failed:" } else { "Assertion failed" };
        self.log_word(head)?;
        for e in rest {
            let (rv, t, r) = self.expr(e)?;
            let o = self.materialise(rv, t.clone(), r);
            self.log_one(o, &t, r)?;
        }
        let rv = self.rt_call("ts_err_end", vec![], Ty::Void, Repr::Int);
        self.emit(StmtKind::Eval(rv));
        self.terminate(Term::Goto(done));
        self.start(done);
        Ok((RValue::Use(Operand::Const(Const::Undef)), Ty::Void, Repr::Int))
    }

    fn console_trace(&mut self, c: &'a CallExpression<'a>) -> R<(RValue, Ty, Repr)> {
        let values = self.logged_values(c)?;
        self.console_trace_logged(values)
    }

    fn console_trace_logged(&mut self, values: Vec<Logged>) -> R<(RValue, Ty, Repr)> {
        let rv = self.rt_call("ts_err_begin", vec![], Ty::Void, Repr::Int);
        self.emit(StmtKind::Eval(rv));
        let head = if values.is_empty() { "Trace" } else { "Trace:" };
        self.log_word(head)?;
        for value in values {
            self.logged_each(value, |b, o, t, r| b.log_one(o, &t, r))?;
        }
        let rv = self.rt_call("ts_err_end", vec![], Ty::Void, Repr::Int);
        self.emit(StmtKind::Eval(rv));
        Ok((RValue::Use(Operand::Const(Const::Undef)), Ty::Void, Repr::Int))
    }

    fn console_time_log_passed(
        &mut self,
        passed: &[Passed<'a>],
        span: Span,
    ) -> R<(RValue, Ty, Repr)> {
        let label = match passed.first() {
            None => Operand::Const(Const::Str(self.intern("default"))),
            Some(p) => {
                let (val, ty, repr) = self.passed(p)?;
                if matches!(ty.inner(), Ty::Undef | Ty::Void) {
                    Operand::Const(Const::Str(self.intern("default")))
                } else if ty.is_opt() || matches!(ty.inner(), Ty::Unknown | Ty::Any) {
                    let out = self.temp(Ty::Str, Repr::F64);
                    let undef = self.is_undefined(val.clone(), &ty);
                    let (absent, present, done) = (self.fresh(), self.fresh(), self.fresh());
                    self.terminate(Term::If { cond: undef, then: absent, else_: present });
                    self.start(absent);
                    let def = Operand::Const(Const::Str(self.intern("default")));
                    self.emit(StmtKind::Assign(Place::Local(out), RValue::Use(def)));
                    self.terminate(Term::Goto(done));
                    self.start(present);
                    let s = self.to_string_op(val, &ty, repr, span)?;
                    self.emit(StmtKind::Assign(Place::Local(out), RValue::Use(s)));
                    self.terminate(Term::Goto(done));
                    self.start(done);
                    Operand::Copy(Place::Local(out))
                } else {
                    self.to_string_op(val, &ty, repr, span)?
                }
            }
        };
        for extra in passed.iter().skip(1) {
            if let Passed::Written(e) = extra {
                let (rv, t, r) = self.expr(e)?;
                let _ = self.materialise(rv, t, r);
            }
        }
        let rv = self.rt_call("ts_console_time_log", vec![label], Ty::Void, Repr::Int);
        self.emit(StmtKind::Eval(rv));
        Ok((RValue::Use(Operand::Const(Const::Undef)), Ty::Void, Repr::Int))
    }

    fn logged_from_passed(&mut self, passed: &[Passed<'a>]) -> R<Vec<Logged>> {
        if passed.len() == 1
            && let Passed::Held(o, ty, _) = &passed[0]
            && let Ty::Array(elem) = ty.inner()
            && matches!(elem.inner(), Ty::Any | Ty::Unknown)
        {
            return Ok(vec![Logged::Each(o.clone(), Arc::unwrap_or_clone(Arc::clone(elem)))]);
        }
        let mut values = Vec::with_capacity(passed.len());
        for p in passed {
            let (o, t, r) = self.passed(p)?;
            values.push(Logged::One(o, t, r));
        }
        Ok(values)
    }

    fn log_word(&mut self, word: &str) -> R<()> {
        let i = self.intern(word);
        let rv =
            self.rt_call("ts_log_str", vec![Operand::Const(Const::Str(i))], Ty::Void, Repr::Int);
        self.emit(StmtKind::Eval(rv));
        Ok(())
    }
}

/// Every `console` member via `Lower::Args`, serving both direct calls and
/// interface witness thunks (`globalThis.console` as `Console`).
pub fn member_args<'a>(b: &mut Builder<'a>, cx: Args<'a>) -> R<(RValue, Ty, Repr)> {
    let prop = cx.name();
    if matches!(prop, "log" | "error" | "warn" | "info" | "debug" | "dirxml") {
        let to_err = matches!(prop, "error" | "warn");
        let values = b.logged_from_passed(&cx.passed)?;
        let dynamic = matches!(values.first(), Some(Logged::Each(_, elem)) if may_be_string(elem))
            || (values.len() > 1 && matches!(values.first(), Some(Logged::One(_, t, _)) if may_be_string(t)));
        if dynamic {
            return b.console_dynamic_logged(values, to_err);
        }
        let begin = if to_err { "ts_err_begin" } else { "ts_log_begin" };
        let end = if to_err { "ts_err_end" } else { "ts_log_end" };
        let rv = b.rt_call(begin, vec![], Ty::Void, Repr::Int);
        b.emit(StmtKind::Eval(rv));
        for value in values {
            b.logged_each(value, |b, o, t, r| b.log_one(o, &t, r))?;
        }
        let rv = b.rt_call(end, vec![], Ty::Void, Repr::Int);
        b.emit(StmtKind::Eval(rv));
        return Ok((RValue::Use(Operand::Const(Const::Undef)), Ty::Void, Repr::Int));
    }
    if prop == "trace" {
        let values = b.logged_from_passed(&cx.passed)?;
        return b.console_trace_logged(values);
    }
    if prop == "dir" {
        let rv = b.rt_call("ts_log_begin", vec![], Ty::Void, Repr::Int);
        b.emit(StmtKind::Eval(rv));
        if let Some(p0) = cx.passed.first() {
            let (o, t, r) = b.passed(p0)?;
            for extra in cx.passed.iter().skip(1) {
                if let Passed::Written(e) = extra {
                    let (rv, et, er) = b.expr(e)?;
                    let _ = b.materialise(rv, et, er);
                }
            }
            b.ins_one(o, &t, r)?;
            let built = b.rt_call("ts_ins_take", vec![], Ty::Str, Repr::F64);
            let sv = b.materialise(built, Ty::Str, Repr::F64);
            let rv = b.rt_call("ts_log_str", vec![sv], Ty::Void, Repr::Int);
            b.emit(StmtKind::Eval(rv));
        }
        let rv = b.rt_call("ts_log_end", vec![], Ty::Void, Repr::Int);
        b.emit(StmtKind::Eval(rv));
        return Ok((RValue::Use(Operand::Const(Const::Undef)), Ty::Void, Repr::Int));
    }
    if prop == "group" || prop == "groupCollapsed" {
        if !cx.passed.is_empty() {
            let values = b.logged_from_passed(&cx.passed)?;
            if let [Logged::Each(arr, _)] = values.as_slice() {
                let len = b.into_temp(RValue::Len(arr.clone()), Ty::Num, Repr::Int);
                let any = b.into_temp(
                    RValue::Binary(BinOp::Gt, len, Operand::Const(Const::Int(0))),
                    Ty::Bool,
                    Repr::Int,
                );
                let (print, after) = (b.fresh(), b.fresh());
                b.terminate(Term::If { cond: any, then: print, else_: after });
                b.start(print);
                b.console_dynamic_logged(values, false)?;
                b.terminate(Term::Goto(after));
                b.start(after);
            } else {
                b.console_dynamic_logged(values, false)?;
            }
        }
        let rv = b.rt_call("ts_console_group", vec![], Ty::Void, Repr::Int);
        b.emit(StmtKind::Eval(rv));
        return Ok((RValue::Use(Operand::Const(Const::Undef)), Ty::Void, Repr::Int));
    }
    if prop == "assert" {
        let Some(p0) = cx.passed.first() else {
            let rv = b.rt_call("ts_err_begin", vec![], Ty::Void, Repr::Int);
            b.emit(StmtKind::Eval(rv));
            b.log_word("Assertion failed")?;
            let rv = b.rt_call("ts_err_end", vec![], Ty::Void, Repr::Int);
            b.emit(StmtKind::Eval(rv));
            return Ok((RValue::Use(Operand::Const(Const::Undef)), Ty::Void, Repr::Int));
        };
        let (co, ct, _) = b.passed(p0)?;
        let cond = b.truthy(co, &ct);
        let fail = b.fresh();
        let done = b.fresh();
        b.terminate(Term::If { cond, then: done, else_: fail });
        b.start(fail);
        let rest_vals = b.logged_from_passed(&cx.passed[1..])?;
        let rv = b.rt_call("ts_err_begin", vec![], Ty::Void, Repr::Int);
        b.emit(StmtKind::Eval(rv));
        let head = if rest_vals.is_empty() { "Assertion failed" } else { "Assertion failed:" };
        b.log_word(head)?;
        for value in rest_vals {
            b.logged_each(value, |b, o, t, r| b.log_one(o, &t, r))?;
        }
        let rv = b.rt_call("ts_err_end", vec![], Ty::Void, Repr::Int);
        b.emit(StmtKind::Eval(rv));
        b.terminate(Term::Goto(done));
        b.start(done);
        return Ok((RValue::Use(Operand::Const(Const::Undef)), Ty::Void, Repr::Int));
    }
    if prop == "table" {
        let Some(p0) = cx.passed.first() else {
            return Ok((RValue::Use(Operand::Const(Const::Undef)), Ty::Void, Repr::Int));
        };
        let (o, ty, repr) = b.passed(p0)?;
        for extra in cx.passed.iter().skip(1) {
            if let Passed::Written(e) = extra {
                let (rv, et, er) = b.expr(e)?;
                let _ = b.materialise(rv, et, er);
            }
        }
        return b.console_table_val(o, ty, repr, cx.span);
    }
    if prop == "timeLog" {
        return b.console_time_log_passed(&cx.passed, cx.span);
    }
    err(
        b.file,
        cx.span,
        format!("`console.{prop}` is declared but not implemented yet"),
    )
}

/// `util.format` and `util.inspect`, which are the console's own walk with
/// the result kept rather than written.
pub fn util_text<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    b.util_text(cx.name(), cx.call)
}

/// Whether a format can only be names: by its type, or by being a list written
/// at the call whose every member is a string.
///
/// The runtime refuses what is not a name in node's words, which end with the
/// value as `util.inspect` writes it, and for an object that is a walk only
/// emitted code can make. A format that can only be names never needs one, so
/// a program that styles with names does not carry the printer.
fn only_names<'a>(b: &Builder<'a>, fmt: &'a Expression<'a>) -> bool {
    fn by_type(t: &Ty, sums: &[crate::infer::SumInfo]) -> bool {
        match t {
            Ty::Array(e) => e.is_str(),
            Ty::Sum(i) => sums
                .get(*i as usize)
                .is_some_and(|s| s.members.iter().all(|m| by_type(m, sums))),
            _ => t.is_str(),
        }
    }
    if by_type(&b.node_ty(fmt.node_id()), &b.a.sums) {
        return true;
    }
    // A list written at the call takes its element type from the position,
    // which declares an `unknown`, so its members are asked one at a time.
    let Expression::ArrayExpression(list) = fmt.without_parentheses() else { return false };
    list.elements
        .iter()
        .all(|e| e.as_expression().is_some_and(|e| b.node_ty(e.node_id()).is_str()))
}

impl<'a> Builder<'a> {
    /// The function the runtime calls for the text of a format that is neither
    /// a name nor a primitive: `util.inspect` of it. One for the program.
    fn style_received(&mut self) -> R<Operand> {
        let name = "ts.style.received";
        if self.lifted.insert(name.to_string()) {
            let saved = self.swap_out();
            let saved_unwind_entry = std::mem::take(&mut self.unwind_entry);
            self.body = Body::new(name.to_string(), (Ty::Str, Repr::F64));
            let value = self.body.new_local(Ty::Unknown, Repr::F64, None);
            self.body.params.push(value);
            let entry = self.fresh();
            self.start_entry(entry);
            let shown = self.assert_inspect(Operand::Copy(Place::Local(value)), &Ty::Unknown, Repr::F64);
            if let Ok(shown) = &shown {
                self.terminate(Term::Return(Some(shown.clone())));
            }
            let body = std::mem::replace(&mut self.body, Body::new(String::new(), (Ty::Void, Repr::Int)));
            self.unwind_entry = saved_unwind_entry;
            self.swap_in(saved);
            if let Err(e) = shown {
                self.lifted.remove(name);
                return Err(e);
            }
            self.extra.push(body);
        }
        Ok(Operand::Const(Const::FnRef(name.to_string())))
    }

    /// `validateStream` as the flag the runtime takes, which is on unless the
    /// member is there and false.
    fn style_validates(&mut self, flag: Operand, ty: &Ty, repr: Repr) -> Operand {
        let out = self.temp(Ty::Bool, Repr::Int);
        let unset = self.is_undefined(flag.clone(), ty);
        let (absent, given, done) = (self.fresh(), self.fresh(), self.fresh());
        self.terminate(Term::If { cond: unset, then: absent, else_: given });
        self.start(absent);
        self.emit(StmtKind::Assign(Place::Local(out), RValue::Use(Operand::Const(Const::Bool(true)))));
        self.terminate(Term::Goto(done));
        self.start(given);
        let (rv, _, _) = self.convert(RValue::Use(flag), ty.clone(), repr, &Ty::Bool, Repr::Int);
        self.emit(StmtKind::Assign(Place::Local(out), rv));
        self.terminate(Term::Goto(done));
        self.start(done);
        Operand::Copy(Place::Local(out))
    }

    /// What a `StyleTextOptions` that may not have been passed asks for:
    /// whether the stream is asked at all, and the stream, absent where
    /// `process.stdout` is the one to ask.
    fn style_options(&mut self, opts: Operand, ty: &Ty) -> R<(Operand, Operand)> {
        let held = ty.inner().clone();
        let (flag_ty, stream_ty) = (Ty::Bool.opt(), Ty::Stdio.opt());
        let validate = self.temp(Ty::Bool, Repr::Int);
        let stream = self.temp(stream_ty.clone(), Repr::F64);
        let missing = self.is_undefined(opts.clone(), ty);
        let (absent, given, done) = (self.fresh(), self.fresh(), self.fresh());
        self.terminate(Term::If { cond: missing, then: absent, else_: given });
        self.start(absent);
        self.emit(StmtKind::Assign(Place::Local(validate), RValue::Use(Operand::Const(Const::Bool(true)))));
        self.emit(StmtKind::Assign(Place::Local(stream), RValue::Use(Operand::Const(Const::Undef))));
        self.terminate(Term::Goto(done));
        self.start(given);
        // Through `member_value`, because the layout is a view wherever a
        // program passes a value of another one that has these members.
        let (flag, got, repr) = self.member_value(opts.clone(), &held, "validateStream", &flag_ty)?;
        let flag = self.into_temp(flag, got.clone(), repr);
        let on = self.style_validates(flag, &got, repr);
        self.emit(StmtKind::Assign(Place::Local(validate), RValue::Use(on)));
        let (to, got, repr) = self.member_value(opts, &held, "stream", &stream_ty)?;
        let (to, _, _) = self.convert(to, got, repr, &stream_ty, Repr::F64);
        self.emit(StmtKind::Assign(Place::Local(stream), to));
        self.terminate(Term::Goto(done));
        self.start(done);
        Ok((Operand::Copy(Place::Local(validate)), Operand::Copy(Place::Local(stream))))
    }

    /// The same two out of options written at the call, each member read
    /// where it stands, so the call makes no object to carry them. `None` is
    /// a literal this cannot read member by member, a spread in it or a
    /// computed key, which is built as the layout and read as any other.
    fn style_options_written(&mut self, written: &'a ObjectExpression<'a>) -> R<Option<(Operand, Operand)>> {
        let mut members = Vec::with_capacity(written.properties.len());
        for p in &written.properties {
            let ObjectPropertyKind::ObjectProperty(p) = p else { return Ok(None) };
            let name = p.key.static_name();
            let known = matches!(name.as_deref(), Some("validateStream" | "stream"));
            if !known || p.computed || p.method || p.kind != PropertyKind::Init {
                return Ok(None);
            }
            members.push((name.as_deref() == Some("stream"), &p.value));
        }
        let mut validate = Operand::Const(Const::Bool(true));
        let mut stream = Operand::Const(Const::Undef);
        for (is_stream, value) in members {
            if is_stream {
                let (rv, t, r) = self.expr_as(value, &Ty::Stdio.opt(), Repr::F64)?;
                stream = self.materialise(rv, t, r);
            } else if let Expression::BooleanLiteral(flag) = value.without_parentheses() {
                validate = Operand::Const(Const::Bool(flag.value));
            } else {
                let want = Ty::Bool.opt();
                let (rv, t, r) = self.expr_as(value, &want, Repr::F64)?;
                let flag = self.materialise(rv, t.clone(), r);
                validate = self.style_validates(flag, &t, r);
            }
        }
        Ok(Some((validate, stream)))
    }
}

/// `util.styleText(format, text[, options])`.
///
/// The format is one style name or a list of them, which the api table cannot
/// spell: a union with no layout in common is interned per program and that
/// table is `'static`. So the parameter is declared `unknown`, the runtime
/// reads the tag to tell the one case from the other, and a value that is
/// neither is refused there, at the call, as node refuses it.
pub fn style_text<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let (Some(fmt), Some(text)) = (
        cx.call.arguments.first().and_then(|a| a.as_expression()),
        cx.call.arguments.get(1).and_then(|a| a.as_expression()),
    ) else {
        return err(b.file, cx.span, "`styleText` takes a format and the text to style");
    };
    let received =
        if only_names(b, fmt) { Operand::Const(Const::Undef) } else { b.style_received()? };
    let (rv, t, r) = b.expr_as(fmt, &Ty::Unknown, Repr::F64)?;
    let f = b.materialise(rv, t, r);
    let (rv, t, r) = b.expr_as(text, &Ty::Str, Repr::F64)?;
    let s = b.materialise(rv, t, r);
    let opts = cx.call.arguments.get(2).and_then(|a| a.as_expression());
    let written = match opts.map(Expression::without_parentheses) {
        Some(Expression::ObjectExpression(o)) => b.style_options_written(o)?,
        _ => None,
    };
    let (validate, stream) = match (written, opts) {
        (Some(read), _) => read,
        (None, None) => (Operand::Const(Const::Bool(true)), Operand::Const(Const::Undef)),
        (None, Some(opts)) => {
            let want = b.api_signature(cx.member, &Ty::Void, cx.span)?.params[2].clone().opt();
            let (rv, t, r) = b.expr_as(opts, &want, Repr::F64)?;
            let o = b.into_temp(rv, t.clone(), r);
            b.style_options(o, &t)?
        }
    };
    let args = vec![f, s, validate, stream, received];
    Ok((b.rt_call("ts_style_text", args, Ty::Str, Repr::F64), Ty::Str, Repr::F64))
}

/// The same member read as a value: a function over its three parameters,
/// the options arriving as the layout the signature names.
pub fn style_text_value<'a>(
    b: &mut Builder<'a>, values: &[(Operand, Ty, Repr)], span: Span,
) -> R<(RValue, Ty, Repr)> {
    let [(format, _, _), (text, _, _), (opts, opts_ty, _)] = values else {
        return err(b.file, span, "`styleText` as a value takes a format, the text and its options");
    };
    let (validate, stream) = b.style_options(opts.clone(), opts_ty)?;
    let received = b.style_received()?;
    let args = vec![format.clone(), text.clone(), validate, stream, received];
    Ok((b.rt_call("ts_style_text", args, Ty::Str, Repr::F64), Ty::Str, Repr::F64))
}

/// A method on a `Console`, which is the global's run against that object's
/// own streams.
///
/// Bind it, run the same walk `console` runs, and put the
/// previous one back. One implementation, which is what node has too.
pub fn bound_member<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let recv = cx.receiver(b)?;
    let was = b.rt_call("ts_console_bind", vec![recv], Ty::Undef, Repr::F64);
    let was = b.into_temp(was, Ty::Undef, Repr::F64);
    let out = b.console_member(cx.name(), cx.call, cx.span)?;
    let back = b.rt_call("ts_console_unbind", vec![was], Ty::Void, Repr::Int);
    b.emit(StmtKind::Eval(back));
    Ok(out)
}

/// Whether `ins_one` has a walk for every value of a type, which is what lets
/// a described box holding one print as the value that went into it.
fn inspectable(a: &crate::infer::Analysis, ty: &Ty, fuel: u32) -> bool {
    if fuel == 0 {
        return true;
    }
    match ty.inner() {
        Ty::Void | Ty::Null | Ty::Undef | Ty::Any | Ty::Unknown | Ty::Str | Ty::StrLit(_) | Ty::StrSet(_)
        | Ty::Bool | Ty::BoolLit(_) | Ty::Num | Ty::NumSet(_) | Ty::BigInt | Ty::Symbol | Ty::Date
        | Ty::RegExp | Ty::Blob | Ty::File | Ty::MatchResult | Ty::TemplateStrings | Ty::TypedArray(_) | Ty::Class(_)
        | Ty::Fn(_) | Ty::Sum(_) | Ty::Union(_) => true,
        Ty::Array(e) | Ty::Dict(e) => inspectable(a, e, fuel - 1),
        // A map or a set is printed from the dense snapshots it keeps, which
        // hold numbers as doubles: where the program holds them as integers,
        // `runtime_array` refuses the walk.
        Ty::Set(e) => snapshot_fits(a, e) && inspectable(a, e, fuel - 1),
        Ty::Map(k, v) => {
            snapshot_fits(a, k) && snapshot_fits(a, v) && inspectable(a, k, fuel - 1) && inspectable(a, v, fuel - 1)
        }
        Ty::Tuple(items) => items.iter().all(|t| inspectable(a, t, fuel - 1)),
        Ty::Shape(i) => a.shapes[*i as usize].fields.iter().all(|f| inspectable(a, &f.ty, fuel - 1)),
        _ => false,
    }
}

fn snapshot_fits(a: &crate::infer::Analysis, elem: &Ty) -> bool {
    !(elem.is_num() && a.elem_repr(elem) == Repr::Int)
}
