//! `console` and the `util.inspect` behind it: what node prints for a value, and
//! the format specifiers that change it.

use super::super::*;
use super::Cx;

impl<'a> Builder<'a> {
    fn console_log(&mut self, c: &'a CallExpression<'a>, to_err: bool) -> R<(RValue, Ty, Repr)> {
        let begin = if to_err { "ts_err_begin" } else { "ts_log_begin" };
        let end = if to_err { "ts_err_end" } else { "ts_log_end" };

        // A literal first argument holding placeholders is a format string, and
        // the plan for it is made here rather than at run time.
        let plan = match c.arguments.first().and_then(|a| a.as_expression()) {
            Some(Expression::StringLiteral(sl)) => {
                Self::format_plan(sl.value.as_str(), c.arguments.len() - 1)
            }
            _ => None,
        };
        if let Some((pieces, used)) = plan {
            return self.console_format(c, to_err, &pieces, used);
        }

        // Every argument is evaluated before the line is opened. That is the
        // order JavaScript uses, and it is what keeps a console.log inside an
        // argument from printing in the middle of this one.
        //
        // A spread is evaluated in its place and written out in its place, one
        // value an element: a tuple's are known here and an array's are a loop.
        // What it holds is printed as a value whatever it is, so a format
        // string arriving through one is text, which is the one way this
        // differs from node and needs an array whose first element is one.
        enum Logged {
            One(Operand, Ty, Repr),
            Tuple(Operand, crate::ty::TupleTy),
            Each(Operand, Ty),
        }
        let mut values = Vec::new();
        for (at, arg) in c.arguments.iter().enumerate() {
            let later = self.rest_impure(c.arguments[at + 1..].iter().map(|a| a.as_expression()));
            if let Argument::SpreadElement(spread) = arg {
                let (rv, t, r) = self.expr(&spread.argument)?;
                let o = self.materialise(rv, t.clone(), r);
                values.push(match t.inner().clone() {
                    Ty::Tuple(items) => Logged::Tuple(o, items),
                    Ty::Array(elem) => Logged::Each(o, *elem),
                    other => {
                        return err(self.file, spread.span, format!("a spread of `{other}` is not an array or a tuple"));
                    }
                });
                continue;
            }
            let Some(e) = arg.as_expression() else {
                return err(self.file, c.span, "this argument is not supported yet in the MIR builder");
            };
            let (rv, t, r) = self.expr(e)?;
            let o = self.materialise(rv, t.clone(), r);
            let o = self.snapshot(o, &t, r, later);
            values.push(Logged::One(o, t, r));
        }

        let rv = self.rt_call(begin, vec![], Ty::Void, Repr::Int);
        self.emit(StmtKind::Eval(rv));
        for value in values {
            match value {
                Logged::One(o, t, r) => self.log_one(o, &t, r)?,
                Logged::Tuple(o, items) => self.walk_tuple(&o, &items, |b, _, ty, load| {
                    let v = b.into_temp(load, ty.clone(), Repr::F64);
                    b.log_one(v, ty, Repr::F64)
                })?,
                Logged::Each(o, elem) => {
                    let repr = self.elem_r(&elem);
                    let base = o.local().expect("a spread array is materialised");
                    self.each_index(&o, |b, index| {
                        let load = RValue::Load(Place::Index { base, index: Box::new(index) });
                        let v = b.into_temp(load, elem.clone(), repr);
                        b.log_one(v, &elem, repr)
                    })?;
                }
            }
        }
        let rv = self.rt_call(end, vec![], Ty::Void, Repr::Int);
        self.emit(StmtKind::Eval(rv));
        Ok((RValue::Use(Operand::Const(Const::Undef)), Ty::Void, Repr::Int))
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
                    self.inspect_described(o.clone(), &of, None)?;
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
            self.ins_one(o, ty, repr, 0)?;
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
    /// here the shape is known, so the `[Object]` at the depth limit is a
    /// constant and the field names are constants too. What the runtime is
    /// left with is the part nothing static can answer, which is how wide each
    /// rendered child came out.
    /// A layout's properties, in one of the orders its values were made in.
    fn inspect_fields(
        &mut self,
        base: LocalId,
        sh: u32,
        shape: &crate::infer::Shape,
        owner: &FieldOwner,
        order: &[String],
        depth: u32,
    ) -> R<()> {
        for name in order {
            let Some((i, f)) = shape.field(name) else { continue };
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
            self.ins_one(fv, &fty, frepr, depth + 1)?;
            if let Some(after) = join {
                self.terminate(Term::Goto(after));
                self.start(after);
            }
        }
        Ok(())
    }

    pub(in crate::build) fn ins_one(&mut self, o: Operand, ty: &Ty, repr: Repr, depth: u32) -> R<()> {
        if *ty == Ty::Any { return self.ins_one(o, &Ty::Unknown, repr, depth); }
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
            self.ins_one(uo, &ut, ur, depth)?;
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
                let s = self.rt_call("ts_regexp_to_str", vec![o], Ty::Str, Repr::F64);
                let sv = self.materialise(s, Ty::Str, Repr::F64);
                let rv = self.rt_call("ts_ins_word", vec![sv], Ty::Void, Repr::Int);
                self.emit(StmtKind::Eval(rv));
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
            Ty::Regex => {
                let rv = self.rt_call("ts_ins_word", vec![o], Ty::Void, Repr::Int);
                self.emit(StmtKind::Eval(rv));
            }
            Ty::Array(_) | Ty::MatchResult | Ty::TypedArray(_) => {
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
                if depth > 2 {
                    match prim {
                        Some(p) => word(self, &format!("[{}]", p.name())),
                        None => word(self, "[Array]"),
                    }
                    return Ok(());
                }
                // A match result is an array of the groups and prints as one,
                // with the two properties node hangs off it after the elements.
                let is_match = matches!(ty.inner(), Ty::MatchResult);
                let elem: Box<Ty> = match ty.inner() {
                    Ty::Array(e) => e.clone(),
                    Ty::TypedArray(p) => Box::new(p.elem_ty()),
                    _ => Box::new(Ty::Str.opt()),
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
                self.ins_one(ev, &et, er, depth + 1)?;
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
                if is_match {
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
                        self.ins_one(v, &vt, vr, depth + 1)?;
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
                    let dict = Ty::Dict(Box::new(Ty::Str.opt()));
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
                    self.ins_one(g, &dict, Repr::F64, depth + 1)?;
                    self.terminate(Term::Goto(join));
                    self.start(join);
                }
                call0(self, "ts_ins_end");
            }
            Ty::Tuple(items) => {
                if depth > 2 {
                    word(self, "[Array]");
                    return Ok(());
                }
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
                    b.ins_one(field, ty, Repr::F64, depth + 1)
                })?;
                call0(self, "ts_ins_end");
            }
            Ty::Shape(sh) => {
                if depth > 2 {
                    word(self, "[Object]");
                    return Ok(());
                }
                let shape = match self.a.shapes.get(sh as usize) {
                    Some(s) => s.clone(),
                    None => return err(self.file, Span::default(), "unknown object layout"),
                };
                // What node writes in front of an object made without a
                // prototype, which a `SELECT`'s row is. The layout carries the
                // flag and is interned apart from the one with the same
                // fields, so nothing a program wrote picks this up.
                if shape.null_proto {
                    let rv =
                        self.rt_call("ts_ins_null_proto_layout", vec![], Ty::Void, Repr::Int);
                    self.emit(StmtKind::Eval(rv));
                }
                let begin = self.rt_call(
                    "ts_ins_begin",
                    vec![Operand::Const(Const::Int(0))],
                    Ty::Void,
                    Repr::Int,
                );
                self.emit(StmtKind::Eval(begin));
                let Some(base) = o.local() else {
                    return err(self.file, Span::default(), "this object cannot be printed yet");
                };
                // The order is the one `Object.keys` answers in, which is the
                // order the keys were written and not the layout order.
                let owner = FieldOwner::Shape(sh);
                self.each_key_order(base, sh, |b, order| b.inspect_fields(base, sh, &shape, &owner, order, depth))?;
                call0(self, "ts_ins_end");
            }
            // A discriminated union prints as whichever member the layout
            // number in its header says it is.
            Ty::Union(_) => {
                let of = ty.inner().clone();
                self.dispatch_members(o, &of, Ty::Void, Repr::Int, Span::default(), |b, value, member| {
                    b.ins_one(value, &member, Repr::F64, depth)?;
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
                        self.inspect_described(o.clone(), &of, Some(depth))?;
                        self.terminate(Term::Goto(join));
                        continue;
                    }
                    // A member comes out of the cell in the form it went in,
                    // and a `number` goes in as a double. Asking the element
                    // representation instead read a cell of sixty-four bits as
                    // an integer, so `0.1` printed as `0`.
                    let mr = Repr::F64;
                    let inner = self.tagged_member_read(&of, &m, o.clone(), mr);
                    self.ins_one(inner, &m, mr, depth)?;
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
                if depth > 2 {
                    word(self, "[Object]");
                    return Ok(());
                }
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
                let va = self.ins_snapshot(o, "ts_record_values", &vt)?;
                let vr = self.a.elem_repr(&vt);
                self.ins_pairs(ka, va, &Ty::Str, Repr::F64, &vt, vr, depth, true)?;
                call0(self, "ts_ins_end");
            }
            Ty::Map(kt, vt) => {
                if depth > 2 {
                    word(self, "[Object]");
                    return Ok(());
                }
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
                self.ins_pairs(ka, va, &kt, kr, &vt, vr, depth, false)?;
                call0(self, "ts_ins_end");
            }
            Ty::Set(et) => {
                if depth > 2 {
                    word(self, "[Object]");
                    return Ok(());
                }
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
                self.ins_pairs(ea, None, &et, er, &et, er, depth, false)?;
                call0(self, "ts_ins_end");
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

    fn inspect_described(&mut self, value: Operand, source: &Ty, depth: Option<u32>) -> R<()> {
        let key = (source.clone(), depth);
        let name = if let Some(name) = self.described_inspectors.get(&key) { name.clone() } else {
            let name = format!("ts.inspect.described.{}", self.described_inspectors.len());
            self.described_inspectors.insert(key, name.clone());
            let saved = self.swap_out();
            self.body = Body::new(name.clone(), (Ty::Void, Repr::Int));
            let input = self.body.new_local(source.clone(), Repr::F64, None);
            self.body.params.push(input);
            let entry = self.fresh();
            self.start_entry(entry);
            let built = self.inspect_described_body(Operand::Copy(Place::Local(input)), source, depth);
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

    fn inspect_described_body(&mut self, value: Operand, source: &Ty, depth: Option<u32>) -> R<()> {
        let join = self.fresh();
        for ty in self.a.described.clone().into_iter().filter(|ty| matches!(ty, Ty::Tuple(_))) {
            let test = RValue::DescIs {
                value: value.clone(), ask: crate::mir::DescAsk::Exact(ty.clone()), tag: self.desc_tag(source),
            };
            let cond = self.into_temp(test, Ty::Bool, Repr::Int);
            let found = self.fresh();
            let next = self.fresh();
            self.terminate(Term::If { cond, then: found, else_: next });
            self.start(found);
            let raw = RValue::SumGet { value: value.clone(), ty: ty.clone(), slot: crate::ty::SumSlot::Desc };
            let raw = self.into_temp(raw, ty.clone(), Repr::F64);
            if let Some(depth) = depth { self.ins_one(raw, &ty, Repr::F64, depth)?; }
            else { self.log_one(raw, &ty, Repr::F64)?; }
            self.terminate(Term::Goto(join));
            self.start(next);
        }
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
        let ty = Ty::Array(Box::new(elem.clone()));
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
        depth: u32,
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
            self.ins_one(kv, kt, kr, depth + 1)?;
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
            self.ins_one(vv, vt, vr, depth + 1)?;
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
    /// node walks every row to find the union of their keys. Here the rows have
    /// a type, so the header is a list of constants and the walk is a loop with
    /// a fixed body: an array of a shape has that shape's columns, an array of
    /// anything else has one `Values` column, and a map has `Key` and `Values`.
    fn console_table(&mut self, c: &'a CallExpression<'a>) -> R<(RValue, Ty, Repr)> {
        if c.arguments.len() > 1 {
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
            Fields(u32, Vec<String>),
            Value,
            Pair,
        }
        let plan = match &inner {
            Ty::Array(elem) => match elem.inner() {
                Ty::Shape(sh) => {
                    let shape = match self.a.shapes.get(*sh as usize) {
                        Some(s) => s.clone(),
                        None => return err(self.file, c.span, "unknown object layout"),
                    };
                    // The columns are the rows' properties in the order they
                    // are first met, which for rows made in more than one
                    // order is known only as the table is walked.
                    if shape.key_orders.len() > 1 {
                        return err(
                            self.file,
                            c.span,
                            "`console.table` over rows whose layout was made in more than one property \
                             order is not built: the columns are in the order the rows first name them",
                        );
                    }
                    let order: Vec<String> = if shape.keys.is_empty() {
                        shape.fields.iter().map(|f| f.name.clone()).collect()
                    } else {
                        shape.keys
                    };
                    Row::Fields(*sh, order)
                }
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
            return err(self.file, c.span, "this collection cannot be tabulated yet");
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
            Row::Fields(_, order) => {
                for name in order.clone() {
                    col(self, &name);
                }
            }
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
            Row::Fields(sh, order) => {
                let shape = self.a.shapes[*sh as usize].clone();
                for name in order {
                    let Some((i, f)) = shape.field(name) else { continue };
                    let (fty, frepr) = (f.ty.clone(), f.repr);
                    let Some(eb) = elem.local() else {
                        return err(self.file, c.span, "this row cannot be tabulated yet");
                    };
                    let fv = self.into_temp(
                        RValue::Load(Place::Field {
                            base: eb,
                            index: i as u32,
                            owner: FieldOwner::Shape(*sh),
                        }),
                        fty.clone(),
                        frepr,
                    );
                    self.table_cell(fv, &fty, frepr)?;
                }
            }
            Row::Value => self.table_cell(elem, &kt, kr)?,
            Row::Pair => {
                self.table_cell(elem, &kt, kr)?;
                let Some(vb) = vbase else {
                    return err(self.file, c.span, "this map cannot be tabulated yet");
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

    /// One cell, inspected at the depth node uses for a table: the value shows
    /// one level and anything inside it is the kind in brackets.
    fn table_cell(&mut self, o: Operand, ty: &Ty, repr: Repr) -> R<()> {
        self.ins_one(o, ty, repr, 2)?;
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
            "isGeneratorObject" => matches!(ty.inner(), T::Gen(_) | T::AsyncGen(_)),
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
        } else {
            // `inspect` writes one value as it appears inside a container, so
            // a string comes back quoted where `format("%s", s)` would not.
            if let Some(e) = c.arguments.first().and_then(|a| a.as_expression()) {
                let (rv, t, r) = self.expr(e)?;
                let o = self.materialise(rv, t.clone(), r);
                self.ins_one(o, &t, r, 0)?;
                let built = self.rt_call("ts_ins_take", vec![], Ty::Str, Repr::F64);
                let sv = self.materialise(built, Ty::Str, Repr::F64);
                let rv = self.rt_call("ts_log_raw", vec![sv], Ty::Void, Repr::Int);
                self.emit(StmtKind::Eval(rv));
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
    fn console_format(
        &mut self,
        c: &'a CallExpression<'a>,
        to_err: bool,
        pieces: &[FmtPiece],
        used: usize,
    ) -> R<(RValue, Ty, Repr)> {
        let begin = if to_err { "ts_err_begin" } else { "ts_log_begin" };
        let end = if to_err { "ts_err_end" } else { "ts_log_end" };
        // The arguments are evaluated before anything is written, which is the
        // order JavaScript uses and what keeps a nested log out of this line.
        let mut vals: Vec<(Operand, Ty, Repr)> = Vec::new();
        for a in &c.arguments[1..] {
            let Some(e) = a.as_expression() else {
                return err(self.file, c.span, "spread arguments are not supported yet in the MIR builder");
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
            FmtKind::Num | FmtKind::Float => {
                let (rv, t, r) =
                    self.convert(RValue::Use(o), ty.clone(), repr, &Ty::Num, Repr::F64);
                let n = self.materialise(rv, t, r);
                let rv = self.rt_call("ts_log_raw_num", vec![n], Ty::Void, Repr::Int);
                self.emit(StmtKind::Eval(rv));
                Ok(())
            }
            FmtKind::Int => {
                let (rv, t, r) =
                    self.convert(RValue::Use(o), ty.clone(), repr, &Ty::Num, Repr::F64);
                let n = self.materialise(rv, t, r);
                let rv = self.rt_call("ts_log_raw_int", vec![n], Ty::Void, Repr::Int);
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
            FmtKind::Inspect => {
                self.ins_one(o, ty, repr, 0)?;
                let built = self.rt_call("ts_ins_take", vec![], Ty::Str, Repr::F64);
                let sv = self.materialise(built, Ty::Str, Repr::F64);
                let rv = self.rt_call("ts_log_raw", vec![sv], Ty::Void, Repr::Int);
                self.emit(StmtKind::Eval(rv));
                Ok(())
            }
        }
    }

    /// A value written with no separator before it, which is what a
    /// substitution is: `%s` glues to the text either side of it.
    fn log_raw_one(&mut self, o: Operand, ty: &Ty, repr: Repr) -> R<()> {
        if !Self::is_scalar_log(ty) {
            self.ins_one(o, ty, repr, 0)?;
            let built = self.rt_call("ts_ins_take", vec![], Ty::Str, Repr::F64);
            let sv = self.materialise(built, Ty::Str, Repr::F64);
            let rv = self.rt_call("ts_log_raw", vec![sv], Ty::Void, Repr::Int);
            self.emit(StmtKind::Eval(rv));
            return Ok(());
        }
        let helper: &'static str = match (ty.inner(), repr) {
            (Ty::Bool, _) => "ts_log_raw_bool",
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
                b'o' | b'O' => FmtKind::Inspect,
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
            self.ins_one(o, &t, r, 0)?;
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

    fn log_word(&mut self, word: &str) -> R<()> {
        let i = self.intern(word);
        let rv =
            self.rt_call("ts_log_str", vec![Operand::Const(Const::Str(i))], Ty::Void, Repr::Int);
        self.emit(StmtKind::Eval(rv));
        Ok(())
    }
}

/// Every `console` member, and the same walk for a method on a `Console`.
pub fn member<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    b.console_member(cx.name(), cx.call, cx.span)
}

/// `util.format` and `util.inspect`, which are the console's own walk with
/// the result kept rather than written.
pub fn util_text<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    b.util_text(cx.name(), cx.call)
}

/// Whether a value of this type is a format `styleText` accepts: one style
/// name, or a list of them.
fn is_style_format(t: &Ty, sums: &[crate::infer::SumInfo]) -> bool {
    match t {
        Ty::Str | Ty::StrLit(_) | Ty::StrSet(_) => true,
        // A list written at the call takes its element type from the
        // position, which declares an `unknown`; the runtime reads the
        // descriptor either way and refuses an element that is not a name.
        Ty::Array(e) => {
            matches!(**e, Ty::Str | Ty::StrLit(_) | Ty::StrSet(_) | Ty::Unknown)
        }
        Ty::Sum(i) => sums
            .get(*i as usize)
            .is_some_and(|s| s.members.iter().all(|m| is_style_format(m, sums))),
        _ => false,
    }
}

/// `util.styleText(format, text[, options])`.
///
/// The format is one style name or a list of them, which the api table cannot
/// spell: a union with no layout in common is interned per program and that
/// table is `'static`. So the parameter is declared `unknown` and the check is
/// here, where the argument's own type is in front of us; the runtime reads
/// the tag to tell the one case from the other.
pub fn style_text<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let (Some(fmt), Some(text)) = (
        cx.call.arguments.first().and_then(|a| a.as_expression()),
        cx.call.arguments.get(1).and_then(|a| a.as_expression()),
    ) else {
        return err(b.file, cx.span, "`styleText` takes a format and the text to style");
    };
    let ft = b.node_ty(fmt.node_id());
    if !is_style_format(ft.inner(), &b.a.sums) {
        return err(
            b.file,
            cx.span,
            format!("`styleText` takes a style name or a list of them, not a `{ft}`"),
        );
    }
    let (rv, t, r) = b.expr_as(fmt, &Ty::Unknown, Repr::F64)?;
    let f = b.materialise(rv, t, r);
    let (rv, t, r) = b.expr_as(text, &Ty::Str, Repr::F64)?;
    let s = b.materialise(rv, t, r);
    let opts = cx.call.arguments.get(2).and_then(|a| a.as_expression());
    let validate = b.literal_flag_opt(opts, "validateStream", cx.span)?.unwrap_or(true);
    let v = Operand::Const(Const::Int(i64::from(validate)));
    Ok((b.rt_call("ts_style_text", vec![f, s, v], Ty::Str, Repr::F64), Ty::Str, Repr::F64))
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
