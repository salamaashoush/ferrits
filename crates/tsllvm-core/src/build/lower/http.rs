//! The `Response` initialiser and the header set an init carries.
//!
//! Written out at the call they are read there, with nothing laid out; held
//! in a value they are read off it a member at a time.

use std::sync::Arc;
use super::super::*;
use super::Cx;

impl<'a> Builder<'a> {
    /// A header set: either a `Headers` the program already has, or an object
    /// written out at the call, which becomes one `append` per name.
    ///
    /// `append` rather than `set`, because it is what makes a repeated name
    /// one row joined by a comma; an object literal cannot repeat a key, but a
    /// `Headers` handed in may already hold one.
    ///
    /// One of these for `new Headers(init)` and for `fetch`'s, because they
    /// are one question and a second would be a second answer to it.
    pub(in crate::build) fn header_set(
        &mut self,
        e: &'a Expression<'a>,
        span: Span,
        what: &str,
    ) -> R<Operand> {
        if let Some(o) = written_out(e) {
            let rv = self.rt_call("ts_headers_new", vec![], Ty::Headers, Repr::F64);
            let hs = self.into_temp(rv, Ty::Headers, Repr::F64);
            for p in &o.properties {
                let ObjectPropertyKind::ObjectProperty(p) = p else { continue };
                let Some(name) = p.key.static_name() else { continue };
                let key = Operand::Const(Const::Str(self.intern(&name)));
                let (rv, t, r) = self.expr_as(&p.value, &Ty::Str, Repr::F64)?;
                let v = self.materialise(rv, t, r);
                let call = self.rt_call(
                    "ts_headers_append",
                    vec![hs.clone(), key, v],
                    Ty::Void,
                    Repr::Int,
                );
                self.emit(StmtKind::Eval(call));
            }
            return Ok(hs);
        }
        let (rv, t, r) = self.expr(e)?;
        let from = self.materialise(rv, t.clone(), r);
        // A copy, which is what filling a header list from an init is: a
        // program that mutated the one it handed over would otherwise change a
        // request it had already made.
        if t == Ty::Headers {
            let rv = self.rt_call("ts_headers_copy", vec![from], Ty::Headers, Repr::F64);
            return Ok(self.into_temp(rv, Ty::Headers, Repr::F64));
        }
        let rv = self.rt_call("ts_headers_new", vec![], Ty::Headers, Repr::F64);
        let hs = self.into_temp(rv, Ty::Headers, Repr::F64);
        self.fill_headers(&hs, from, &t, span, what)?;
        Ok(hs)
    }

    /// The standard's "fill a header list" for an init that is a value: each
    /// entry of whichever of its forms the type says, appended to `into`. A
    /// union of the forms is told apart by its tag, and `undefined` fills
    /// nothing.
    pub(in crate::build) fn fill_headers(
        &mut self,
        into: &Operand,
        value: Operand,
        ty: &Ty,
        span: Span,
        what: &str,
    ) -> R<()> {
        if !self.a.fills_headers(ty)
            && !(matches!(ty.inner(), Ty::Any | Ty::Unknown)
                && self.graph.unit(self.file).program.source_type.is_javascript())
        {
            return err(
                self.file,
                span,
                format!(
                    "`{what}`'s headers are a `Headers`, a record of strings, an array of \
                     `[name, value]` pairs or an object of strings, and this is a `{}`",
                    self.a.show(ty)
                ),
            );
        }
        self.fill_pairs(into, value, ty, span, &PairSink::HEADERS)
    }

    /// The pairs an init names, appended to a list of names and values: a
    /// list of the same kind, a record, an array of `[name, value]`, an
    /// object of strings, or a union of those.
    pub(in crate::build) fn fill_pairs(
        &mut self,
        into: &Operand,
        value: Operand,
        ty: &Ty,
        span: Span,
        sink: &PairSink,
    ) -> R<()> {
        self.where_present(value, ty, |b, value, held| {
            match held {
                same if *same == sink.same => b.eval(sink.from, vec![into.clone(), value]),
                Ty::Dict(_) => b.eval(sink.record, vec![into.clone(), value]),
                // Lists of two, which the runtime holds to their length.
                Ty::Array(pair) if matches!(pair.inner(), Ty::Array(_)) => {
                    b.eval(sink.lists, vec![into.clone(), value]);
                }
                Ty::Array(pair) => {
                    let Ty::Tuple(items) = &**pair else { return Ok(()) };
                    // A pair is given a layout wherever a program writes
                    // one, so a union that names the form in a program that
                    // never does has an arm nothing can reach.
                    let Some(&layout) = b.a.tuple_shape.get(items.as_slice()) else {
                        b.eval("ts_unknown_cast", vec![]);
                        b.terminate(Term::Unreachable);
                        let after = b.fresh();
                        b.start(after);
                        return Ok(());
                    };
                    let held = b.elem_r(pair);
                    b.walk_array_value(value, pair, held, |b, item, _, _| {
                        let Some(base) = item.local() else { return Ok(()) };
                        let mut entry = Vec::with_capacity(3);
                        entry.push(into.clone());
                        for index in 0..2 {
                            let load = RValue::Load(Place::Field { base, index, owner: FieldOwner::Tuple(layout) });
                            entry.push(b.into_temp(load, Ty::Str, Repr::F64));
                        }
                        b.eval(sink.pair, entry);
                        Ok(())
                    })?;
                }
                // An object of strings is its properties in the order it
                // defined them, which a record of them is.
                Ty::Shape(layout) => {
                    let record = Ty::Dict(Arc::new(Ty::Str));
                    let rv = b.dict_new(&Ty::Str, record.clone());
                    let entries = b.into_temp(rv, record, Repr::F64);
                    b.layout_into_record(&entries, &value, *layout, &Ty::Str, span)?;
                    b.eval(sink.record, vec![into.clone(), entries]);
                }
                sum @ Ty::Sum(_) => {
                    b.dispatch_members(value, sum, Ty::Void, Repr::Int, span, |b, member, held| {
                        b.fill_pairs(into, member, &held, span, sink)?;
                        Ok((RValue::Use(Operand::Const(Const::Undef)), Ty::Void, Repr::Int))
                    })?;
                }
                _ => {}
            }
            Ok(())
        })
    }

    /// Runs `visit` with a value where it is there, at the type it has then,
    /// and steps over it where it is `undefined` or `null`.
    pub(in crate::build) fn where_present(
        &mut self,
        value: Operand,
        ty: &Ty,
        visit: impl FnOnce(&mut Self, Operand, &Ty) -> R<()>,
    ) -> R<()> {
        let held = ty.inner().clone();
        if matches!(held, Ty::Undef | Ty::Void | Ty::Null) {
            return Ok(());
        }
        let absent = self.is_nullish(value.clone(), ty);
        if matches!(absent, Operand::Const(Const::Bool(false))) {
            return visit(self, value, &held);
        }
        let (there, join) = (self.fresh(), self.fresh());
        self.terminate(Term::If { cond: absent, then: join, else_: there });
        self.start(there);
        let (rv, t, r) = self.convert_unguarded(RValue::Use(value), ty.clone(), Repr::F64, &held, Repr::F64);
        let value = self.materialise(rv, t, r);
        visit(self, value, &held)?;
        self.terminate(Term::Goto(join));
        self.start(join);
        Ok(())
    }

    /// A call made for what it does.
    pub(in crate::build) fn eval(&mut self, helper: &'static str, args: Vec<Operand>) {
        let call = self.rt_call(helper, args, Ty::Void, Repr::Int);
        self.emit(StmtKind::Eval(call));
    }

    /// A member of an init held as a value: the property of its layout under
    /// that name, with the type the layout gives it, or nothing where the
    /// layout has none.
    pub(in crate::build) fn init_member(
        &mut self,
        init: &Operand,
        held: &Ty,
        name: &str,
        span: Span,
    ) -> R<Option<(Operand, Ty)>> {
        let read = match held {
            Ty::Shape(_) => self.named_field_value(init, held, name, span)?,
            Ty::Iface(layout) => match self.a.shapes[*layout as usize].field(name).map(|(_, f)| f.clone()) {
                Some(f) if f.optional => {
                    // A view reads the value under it, which may not have a
                    // property the view only says it might.
                    self.require_property_receiver(init.clone());
                    let key = Operand::Const(Const::Str(self.intern(name)));
                    let has = self.object_has_property(init.clone(), held, key, true)?;
                    let has = self.into_temp(has, Ty::Bool, Repr::Int);
                    let out = self.temp(f.ty.clone(), Repr::F64);
                    self.emit(StmtKind::Assign(Place::Local(out), RValue::Use(zero_of(&f.ty, Repr::F64))));
                    let (there, join) = (self.fresh(), self.fresh());
                    self.terminate(Term::If { cond: has, then: there, else_: join });
                    self.start(there);
                    let (rv, _, _) = self.member_value(init.clone(), held, name, &f.ty)?;
                    self.emit(StmtKind::Assign(Place::Local(out), rv));
                    self.terminate(Term::Goto(join));
                    self.start(join);
                    return Ok(Some((Operand::Copy(Place::Local(out)), f.ty)));
                }
                Some(f) => Some(self.member_value(init.clone(), held, name, &f.ty)?),
                None => None,
            },
            // A value the runtime lays out with the property, a `Response`
            // handed over as the init of another: node reads the init's
            // members off whatever object it is given.
            other if let Some(property) = crate::api::property_on(other, name) => {
                let ty = self.api_signature(property, other, span)?.ret;
                Some(self.member_value(init.clone(), other, name, &ty)?)
            }
            _ => None,
        };
        Ok(read.map(|(rv, ty, repr)| {
            let (rv, _, _) = self.convert(rv, ty.clone(), repr, &ty, Repr::F64);
            (self.materialise(rv, ty.clone(), Repr::F64), ty)
        }))
    }

    /// A `Response` init, applied to the response.
    ///
    /// Written out at the call, `{ status, headers }`, its names were read by
    /// the checker and are read again here rather than carried, because the
    /// two halves of a member are meant to be able to disagree about nothing:
    /// what this walks is the same literal, and nothing is laid out for it.
    /// The values are ordinary expressions, so a status computed at run time
    /// works and a misspelled option still cannot. Any other init is a value,
    /// and its members are read off its layout.
    pub(in crate::build) fn response_init(&mut self, res: &Operand, init: &'a Expression<'a>) -> R<()> {
        let Some(o) = written_out(init) else { return self.response_init_value(res, init) };
        for p in &o.properties {
            let ObjectPropertyKind::ObjectProperty(p) = p else { continue };
            let Some(name) = p.key.static_name() else { continue };
            match name.as_ref() {
                "status" => {
                    let (rv, ty, repr) = self.expr(&p.value)?;
                    let v = self.convert(rv, ty, repr, &Ty::Num, Repr::F64);
                    let v = self.materialise(v.0, Ty::Num, Repr::F64);
                    let call =
                        self.rt_call("ts_msg_set_status", vec![res.clone(), v], Ty::Void, Repr::Int);
                    self.emit(StmtKind::Eval(call));
                }
                "statusText" => {
                    let (rv, ty, repr) = self.expr_as(&p.value, &Ty::Str, Repr::F64)?;
                    let text = self.materialise(rv, ty, repr);
                    self.eval("ts_msg_set_status_text", vec![res.clone(), text]);
                }
                "headers" => self.response_init_headers(res, &p.value)?,
                _ => {}
            }
        }
        Ok(())
    }

    /// The header set of an init, as one `set` per name. That is the same
    /// call `response.headers.set` makes, so there is one place the ownership
    /// of a header's bytes is decided rather than two. A set that is a value
    /// is filled as the standard fills one, over what the body brought.
    fn response_init_headers(&mut self, res: &Operand, init: &'a Expression<'a>) -> R<()> {
        let Some(o) = written_out(init) else {
            let (rv, ty, repr) = self.expr(init)?;
            let value = self.materialise(rv, ty.clone(), repr);
            return self.response_headers_value(res, value, &ty, init.span());
        };
        if o.properties.is_empty() {
            return Ok(());
        }
        let rv = self.rt_call("ts_msg_headers", vec![res.clone()], Ty::Headers, Repr::F64);
        let hs = self.into_temp(rv, Ty::Headers, Repr::F64);
        // The standard fills the init first and adds the body's type after
        // it where the init named none, so a type the init names takes its
        // own place in the order and the body's goes to the end.
        let names_type = o.properties.iter().any(|p| {
            matches!(p, ObjectPropertyKind::ObjectProperty(p)
                if p.key.static_name().is_some_and(|n| n.eq_ignore_ascii_case("content-type")))
        });
        if names_type {
            let key = Operand::Const(Const::Str(self.intern("content-type")));
            self.eval("ts_headers_delete", vec![hs.clone(), key]);
        }
        for p in &o.properties {
            let ObjectPropertyKind::ObjectProperty(p) = p else { continue };
            let Some(name) = p.key.static_name() else { continue };
            let key = Operand::Const(Const::Str(self.intern(&name)));
            let (rv, ty, repr) = self.expr(&p.value)?;
            let v = self.materialise(rv, ty, repr);
            let call = self.rt_call(
                "ts_headers_set",
                vec![hs.clone(), key, v],
                Ty::Void,
                Repr::Int,
            );
            self.emit(StmtKind::Eval(call));
        }
        if !names_type {
            self.eval("ts_response_type_last", vec![res.clone()]);
        }
        Ok(())
    }

    fn response_headers_value(&mut self, res: &Operand, value: Operand, ty: &Ty, span: Span) -> R<()> {
        if !self.a.fills_headers(ty)
            && !(matches!(ty.inner(), Ty::Any | Ty::Unknown)
                && self.graph.unit(self.file).program.source_type.is_javascript())
        {
            return err(
                self.file,
                span,
                format!(
                    "the headers of a `Response` init are a `Headers`, a record of strings, an array \
                     of `[name, value]` pairs or an object of strings, and this is a `{}`",
                    self.a.show(ty)
                ),
            );
        }
        self.where_present(value, ty, |b, value, held| {
            let rv = b.rt_call("ts_headers_new", vec![], Ty::Headers, Repr::F64);
            let filled = b.into_temp(rv, Ty::Headers, Repr::F64);
            b.fill_headers(&filled, value, held, span, "new Response")?;
            b.eval("ts_response_init_headers", vec![res.clone(), filled]);
            Ok(())
        })
    }

    /// An init held in a value: the members the standard names read off its
    /// layout, in the order the standard reads them, each `undefined` where
    /// the layout has none or the value left it out.
    fn response_init_value(&mut self, res: &Operand, init: &'a Expression<'a>) -> R<()> {
        let span = init.span();
        let (rv, ty, repr) = self.expr(init)?;
        let value = self.materialise(rv, ty.clone(), repr);
        if !matches!(ty.inner(), Ty::Shape(_) | Ty::Iface(_) | Ty::Undef | Ty::Void | Ty::Response) || ty.nullish().is_some_and(|n| n.null) {
            return err(
                self.file,
                span,
                format!("a `Response` init is an object, and this is a `{}`", self.a.show(&ty)),
            );
        }
        self.where_present(value, &ty, |b, value, held| {
            let undefined = Ty::Num.opt();
            let status = match b.init_member(&value, held, "status", span)? {
                Some((v, t)) if t.inner().is_num() && t.nullish().is_none_or(|n| !n.null) => {
                    let (rv, _, _) = b.convert(RValue::Use(v), t, Repr::F64, &undefined, Repr::F64);
                    b.materialise(rv, undefined.clone(), Repr::F64)
                }
                Some((_, t)) if t.inner() != &Ty::Undef => {
                    return err(b.file, span, format!("`status` in a `Response` init is a number, and this is a `{}`", b.a.show(&t)));
                }
                _ => {
                    let (rv, _, _) =
                        b.convert(RValue::Use(Operand::Const(Const::Undef)), Ty::Undef, Repr::F64, &undefined, Repr::F64);
                    b.materialise(rv, undefined.clone(), Repr::F64)
                }
            };
            let text = match b.init_member(&value, held, "statusText", span)? {
                Some((v, t)) if t.inner().is_str() && t.nullish().is_none_or(|n| !n.null) => v,
                Some((_, t)) if t.inner() != &Ty::Undef => {
                    return err(b.file, span, format!("`statusText` in a `Response` init is a string, and this is a `{}`", b.a.show(&t)));
                }
                _ => Operand::Const(Const::Undef),
            };
            b.eval("ts_response_init", vec![res.clone(), status, text]);
            if let Some((headers, t)) = b.init_member(&value, held, "headers", span)? {
                b.response_headers_value(res, headers, &t, span)?;
            }
            b.eval("ts_response_init_done", vec![res.clone()]);
            Ok(())
        })
    }

    /// The response a body makes, for a body whose kind the type says or its
    /// tag does: the standard's body extraction, each kind with the media
    /// type it brings.
    pub(in crate::build) fn response_of_body(&mut self, value: Operand, ty: &Ty, span: Span) -> R<(RValue, Ty, Repr)> {
        let none = |b: &mut Self| b.rt_call("ts_response_new", vec![Operand::Const(Const::Undef)], Ty::Response, Repr::F64);
        let held = ty.inner().clone();
        if matches!(held, Ty::Undef | Ty::Void | Ty::Null) {
            return Ok((none(self), Ty::Response, Repr::F64));
        }
        let absent = self.is_nullish(value.clone(), ty);
        if !matches!(absent, Operand::Const(Const::Bool(false))) {
            let out = self.temp(Ty::Response, Repr::F64);
            let (empty, full, join) = (self.fresh(), self.fresh(), self.fresh());
            self.terminate(Term::If { cond: absent, then: empty, else_: full });
            self.start(empty);
            let rv = none(self);
            self.emit(StmtKind::Assign(Place::Local(out), rv));
            self.terminate(Term::Goto(join));
            self.start(full);
            let (rv, t, r) = self.convert_unguarded(RValue::Use(value), ty.clone(), Repr::F64, &held, Repr::F64);
            let value = self.materialise(rv, t, r);
            let (rv, _, _) = self.response_of_held(value, &held, span)?;
            self.emit(StmtKind::Assign(Place::Local(out), rv));
            self.terminate(Term::Goto(join));
            self.start(join);
            return Ok((RValue::Use(Operand::Copy(Place::Local(out))), Ty::Response, Repr::F64));
        }
        self.response_of_held(value, &held, span)
    }

    fn response_of_held(&mut self, value: Operand, held: &Ty, span: Span) -> R<(RValue, Ty, Repr)> {
        let made = |b: &mut Self, helper: &'static str, body: Operand| {
            Ok((b.rt_call(helper, vec![body], Ty::Response, Repr::F64), Ty::Response, Repr::F64))
        };
        match held {
            Ty::Undef | Ty::Void | Ty::Null => made(self, "ts_response_new", Operand::Const(Const::Undef)),
            Ty::Str | Ty::StrLit(_) | Ty::StrSet(_) => made(self, "ts_response_new", value),
            Ty::TypedArray(_) => made(self, "ts_response_new_bytes", value),
            Ty::ReadableStream(_) => made(self, "ts_response_new_stream", value),
            Ty::Blob => made(self, "ts_response_new_blob", value),
            Ty::ArrayBuffer => {
                let bytes = self.buffer_bytes(value, None);
                made(self, "ts_response_new_bytes", bytes)
            }
            Ty::Shape(layout) | Ty::Iface(layout) if self.a.is_buffer_view(*layout) => {
                let bytes = self.view_bytes(&value, held, span)?;
                made(self, "ts_response_new_bytes", bytes)
            }
            // Serialised, and it brings its own media type with it.
            Ty::SearchParams => {
                let rv = self.rt_call("ts_params_to_string", vec![value], Ty::Str, Repr::F64);
                let text = self.into_temp(rv, Ty::Str, Repr::F64);
                let rv = self.rt_call("ts_response_new", vec![text], Ty::Response, Repr::F64);
                let res = self.into_temp(rv, Ty::Response, Repr::F64);
                let rv = self.rt_call("ts_msg_headers", vec![res.clone()], Ty::Headers, Repr::F64);
                let hs = self.into_temp(rv, Ty::Headers, Repr::F64);
                let name = Operand::Const(Const::Str(self.intern("content-type")));
                let form = Operand::Const(Const::Str(self.intern("application/x-www-form-urlencoded;charset=UTF-8")));
                self.eval("ts_headers_set", vec![hs, name, form]);
                Ok((RValue::Use(res), Ty::Response, Repr::F64))
            }
            // Encoded under a boundary made for this body, which the media
            // type carries.
            Ty::FormData(_) => {
                let rv = self.rt_call("ts_formdata_boundary", vec![], Ty::Str, Repr::F64);
                let boundary = self.into_temp(rv, Ty::Str, Repr::F64);
                let bytes_ty = Ty::TypedArray(crate::ty::Prim::U8);
                let rv = self.rt_call("ts_formdata_encode", vec![value, boundary.clone()], bytes_ty.clone(), Repr::F64);
                let bytes = self.into_temp(rv, bytes_ty, Repr::F64);
                let rv = self.rt_call("ts_response_new_bytes", vec![bytes], Ty::Response, Repr::F64);
                let res = self.into_temp(rv, Ty::Response, Repr::F64);
                let rv = self.rt_call("ts_msg_headers", vec![res.clone()], Ty::Headers, Repr::F64);
                let hs = self.into_temp(rv, Ty::Headers, Repr::F64);
                self.eval("ts_formdata_content_type", vec![hs, boundary]);
                Ok((RValue::Use(res), Ty::Response, Repr::F64))
            }
            sum @ Ty::Sum(_) => self.dispatch_members(value, sum, Ty::Response, Repr::F64, span, |b, member, held| {
                b.response_of_held(member, &held, span)
            }),
            other => err(
                self.file,
                span,
                format!("a `{}` is not a body a `Response` can hold", self.a.show(other)),
            ),
        }
    }

    /// The bytes of an `ArrayBuffer`, the whole of it or a run of it, as the
    /// view a byte body is taken from.
    pub(in crate::build) fn buffer_bytes(&mut self, buffer: Operand, run: Option<(Operand, Operand)>) -> Operand {
        let nought = || Operand::Const(Const::F64(0f64.to_bits()));
        let (offset, length, given) = match run {
            Some((offset, length)) => (offset, length, 1),
            None => (nought(), nought(), 0),
        };
        let bytes = Ty::TypedArray(crate::ty::Prim::U8);
        let rv = self.rt_call(
            "ts_buffer_view",
            vec![buffer, Operand::Const(Const::Int(1)), offset, length, Operand::Const(Const::Int(given))],
            bytes.clone(),
            Repr::F64,
        );
        self.into_temp(rv, bytes, Repr::F64)
    }

    /// The bytes an `ArrayBufferView` covers: its buffer, from where the view
    /// starts and as far as it runs.
    pub(in crate::build) fn view_bytes(&mut self, view: &Operand, held: &Ty, span: Span) -> R<Operand> {
        let mut parts = Vec::with_capacity(3);
        for name in ["buffer", "byteOffset", "byteLength"] {
            let Some((v, t)) = self.init_member(view, held, name, span)? else {
                return err(self.file, span, format!("this view has no `{name}`"));
            };
            let want = if name == "buffer" { Ty::ArrayBuffer } else { Ty::Num };
            let (rv, t, r) = self.convert(RValue::Use(v), t, Repr::F64, &want, Repr::F64);
            parts.push(self.materialise(rv, t, r));
        }
        let length = parts.pop().expect("three parts");
        let offset = parts.pop().expect("three parts");
        let buffer = parts.pop().expect("three parts");
        Ok(self.buffer_bytes(buffer, Some((offset, length))))
    }
}

/// An init written out at the call with every name written too, which is the
/// one read while compiling; the checker's `written_out` is the same test.
pub(in crate::build) fn written_out<'a>(e: &'a Expression<'a>) -> Option<&'a ObjectExpression<'a>> {
    let Expression::ObjectExpression(o) = e.without_parentheses() else { return None };
    o.properties
        .iter()
        .all(|p| matches!(p, ObjectPropertyKind::ObjectProperty(p) if p.key.static_name().is_some()))
        .then_some(&**o)
}

/// Where `fill_pairs` puts what it reads: the helper taking another list of
/// the same kind, the one taking a record, and the one taking a pair.
pub(in crate::build) struct PairSink {
    pub same: Ty,
    pub from: &'static str,
    pub record: &'static str,
    pub pair: &'static str,
    pub lists: &'static str,
}

impl PairSink {
    pub const HEADERS: PairSink = PairSink {
        same: Ty::Headers,
        from: "ts_headers_fill_from",
        record: "ts_headers_fill_record",
        pair: "ts_headers_fill",
        lists: "ts_headers_fill_lists",
    };
    pub const PARAMS: PairSink = PairSink {
        same: Ty::SearchParams,
        from: "ts_params_fill_from",
        record: "ts_params_fill_record",
        pair: "ts_params_append",
        lists: "ts_params_fill_lists",
    };
}

/// `serve(port, handler[, host])`, or `serve({ port, hostname, fetch })`.
///
/// The options written out are read where they are written, each an
/// ordinary expression, so a port the program worked out is as good as one
/// it wrote; a name `serve` does not read is a compile error naming it. A
/// port left out is 3000, which Bun's `serve` and `@hono/node-server` both
/// default to, and the host stays loopback for the reason the positional form
/// gives.
pub fn serve<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let args: Vec<&'a Expression<'a>> = cx.call.arguments.iter().filter_map(|a| a.as_expression()).collect();
    let handler_ty = Ty::Fn(Arc::new(crate::ty::FnTy::new(
        vec![Ty::Request],
        Ty::Awaitable(Arc::new(Ty::Response)),
    )));
    let ret = Ty::Promise(Arc::new(Ty::Server));
    let loopback = |b: &mut Builder<'a>| Operand::Const(Const::Str(b.intern("127.0.0.1")));
    let Some(&first) = args.first() else {
        return err(b.file, cx.span, "`serve` takes its options, or a port and a handler");
    };
    let (host, port, handler) = if let Expression::ObjectExpression(o) = first.without_parentheses() {
        let mut host = None;
        let mut port = None;
        let mut handler = None;
        let mut workers = None;
        for p in &o.properties {
            let ObjectPropertyKind::ObjectProperty(p) = p else {
                return err(b.file, o.span, "`serve`'s options are written out, not spread");
            };
            let Some(name) = p.key.static_name().filter(|_| !p.computed && !p.method && p.kind == PropertyKind::Init) else {
                return err(b.file, p.span, "`serve`'s options are named properties");
            };
            match name.as_ref() {
                "port" => {
                    let (rv, t, r) = b.expr_as(&p.value, &Ty::Num, Repr::F64)?;
                    port = Some(b.materialise(rv, t, r));
                }
                "hostname" => {
                    let (rv, t, r) = b.expr_as(&p.value, &Ty::Str, Repr::F64)?;
                    host = Some(b.materialise(rv, t, r));
                }
                "fetch" => {
                    let (rv, t, r) = b.expr_as(&p.value, &handler_ty, Repr::F64)?;
                    handler = Some(b.materialise(rv, t, r));
                }
                "workers" => {
                    let (rv, t, r) = b.expr_as(&p.value, &Ty::Num, Repr::F64)?;
                    workers = Some(b.materialise(rv, t, r));
                }
                other => {
                    return err(
                        b.file,
                        p.span,
                        format!("`serve` reads `port`, `hostname`, `fetch` and `workers`, and this object has a `{other}`"),
                    );
                }
            }
        }
        let Some(handler) = handler else {
            return err(b.file, o.span, "`serve`'s options need a `fetch`, the handler each request is answered by");
        };
        let host = match host {
            Some(h) => h,
            None => loopback(b),
        };
        let port = port.unwrap_or(Operand::Const(Const::F64(3000f64.to_bits())));
        if let Some(workers) = workers {
            let Some(entry) = b.graph.serve_entry(b.file) else {
                return err(b.file, cx.span, "`serve`'s `workers` has no entry point for this file");
            };
            let args = vec![
                host,
                port,
                handler,
                workers,
                Operand::Const(Const::FnRef(crate::build::worker_body_name(entry))),
                Operand::Const(Const::FnRef(crate::build::worker_end_name(entry))),
            ];
            return Ok((b.rt_call("ts_serve_workers", args, ret.clone(), Repr::F64), ret, Repr::F64));
        }
        (host, port, handler)
    } else {
        let (rv, t, r) = b.expr_as(first, &Ty::Num, Repr::F64)?;
        let port = b.materialise(rv, t, r);
        let Some(&h) = args.get(1) else {
            return err(b.file, cx.span, "`serve` takes a port and a handler");
        };
        let (rv, t, r) = b.expr_as(h, &handler_ty, Repr::F64)?;
        let handler = b.materialise(rv, t, r);
        let host = match args.get(2) {
            Some(&e) => {
                let (rv, t, r) = b.expr_as(e, &Ty::Str, Repr::F64)?;
                b.materialise(rv, t, r)
            }
            None => loopback(b),
        };
        (host, port, handler)
    };
    Ok((b.rt_call("ts_serve", vec![host, port, handler], ret.clone(), Repr::F64), ret, Repr::F64))
}
