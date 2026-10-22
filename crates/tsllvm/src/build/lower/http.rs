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
        if !self.a.fills_headers(ty) {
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
        if !self.a.fills_headers(ty) {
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

/// `http.createServer(requestListener?)`.
///
/// The server exists before it is bound, which is node's shape, and the
/// argument is the same registration `on("request", ...)` makes. Writing it as
/// two members would be two ways to reach one list.
pub fn create_server<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let made = b.rt_call("ts_http_create_server", vec![], Ty::HttpServer, Repr::F64);
    let server = b.into_temp(made, Ty::HttpServer, Repr::F64);
    if let Some(e) = cx.call.arguments.first().and_then(|a| a.as_expression()) {
        let want = Ty::Fn(Arc::new(crate::ty::FnTy::new(
            vec![Ty::IncomingMessage, Ty::ServerResponse],
            Ty::Void,
        )));
        let (crv, ct, cr) = b.expr_as(e, &want, Repr::F64)?;
        let cb = b.materialise(crv, ct, cr);
        // The runtime builds the response it hands over and cannot name the
        // shape of what it built, so the pair that releases a message travels
        // with the registration.
        let ops = Operand::Const(Const::ElemOps(Ty::ServerResponse));
        let call = b.rt_call(
            "ts_http_on_request",
            vec![server.clone(), cb, Operand::Const(Const::F64(0f64.to_bits())), ops],
            Ty::Void,
            Repr::Int,
        );
        b.emit(StmtKind::Eval(call));
    }
    Ok((RValue::Use(server), Ty::HttpServer, Repr::F64))
}

/// `server.listen(port[, host][, callback])`, which answers the server the way
/// node's does and reports the bind through `listening` or the callback.
pub fn listen<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let recv = cx.receiver(b)?;
    let (host, port, cb) = b.port_host_callback(&cx)?;
    if let Some(listener) = cb {
        let call = b.rt_call(
            "ts_http_on_listening",
            vec![
                recv.clone(),
                listener,
                Operand::Const(Const::F64(0f64.to_bits())),
                Operand::Const(Const::ElemOps(Ty::Num)),
            ],
            Ty::Void,
            Repr::Int,
        );
        b.emit(StmtKind::Eval(call));
    }
    let call = b.rt_call("ts_http_listen", vec![recv.clone(), host, port], Ty::Void, Repr::Int);
    b.emit(StmtKind::Eval(call));
    Ok((RValue::Use(recv), Ty::HttpServer, Repr::F64))
}

/// `server.close([callback])`, node's: the callback is a one-time `close`
/// listener and the server answers itself, so registrations chain.
pub fn close<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let recv = cx.receiver(b)?;
    if let Some(cbe) = cx.call.arguments.first().and_then(|a| a.as_expression()) {
        let Some(ev) = crate::api::event::find("http.Server.prototype", "close", false) else {
            return err(b.file, cx.span, "`http.Server` has no `close` event");
        };
        let want = crate::api::event::listener_ty_built(b.a, ev, &cx.recv_ty);
        let (crv, ct, cr) = b.expr_as(cbe, &want, Repr::F64)?;
        let cb = b.materialise(crv, ct, cr);
        let call = b.rt_call(
            ev.set,
            vec![
                recv.clone(),
                cb,
                Operand::Const(Const::F64(1f64.to_bits())),
                Operand::Const(Const::ElemOps(Ty::Num)),
            ],
            Ty::Void,
            Repr::Int,
        );
        b.emit(StmtKind::Eval(call));
    }
    // The promise is `done`'s, which `Server.done()` already hands out; node
    // answers the server here, so the temporary holding it is released by
    // the counting pass as one nothing reads.
    let promise = Ty::Promise(Arc::new(Ty::Void));
    let rv = b.rt_call("ts_http_close_node", vec![recv.clone()], promise.clone(), Repr::F64);
    let _ = b.into_temp(rv, promise, Repr::F64);
    Ok((RValue::Use(recv), cx.recv_ty.clone(), cx.repr))
}

/// `res.writeHead(status[, statusMessage][, headers])`.
///
/// All three of node's shapes, and the headers are read where they are written
/// rather than laid out as a value: the names are literals, so what crosses is
/// one `set` each. That is the same builder `fetch`'s init and `new Headers`
/// use, which is what keeps the three from disagreeing about what a header
/// set is.
pub fn write_head<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let recv = cx.receiver(b)?;
    let Some(e) = cx.call.arguments.first().and_then(|a| a.as_expression()) else {
        return err(b.file, cx.span, "`writeHead` needs a status".to_string());
    };
    let (rv, t, r) = b.expr_as(e, &Ty::Num, Repr::F64)?;
    let status = b.materialise(rv, t, r);
    let call = b.rt_call("ts_res_status", vec![recv.clone(), status], Ty::Void, Repr::Int);
    b.emit(StmtKind::Eval(call));

    // The second argument is a reason phrase or the headers, which is what
    // node tells apart by its type and this tells apart by its type too.
    let mut rest = cx.call.arguments.iter().skip(1).filter_map(|a| a.as_expression());
    let mut headers = None;
    if let Some(second) = rest.next() {
        let is_object = matches!(second.without_parentheses(), Expression::ObjectExpression(_));
        if is_object {
            headers = Some(second);
        } else {
            let (rv, t, r) = b.expr_as(second, &Ty::Str, Repr::F64)?;
            let text = b.materialise(rv, t, r);
            let call = b.rt_call(
                "ts_res_set_status_message",
                vec![recv.clone(), text],
                Ty::Void,
                Repr::Int,
            );
            b.emit(StmtKind::Eval(call));
            headers = rest.next();
        }
    }
    if let Some(e) = headers {
        let Expression::ObjectExpression(o) = e.without_parentheses() else {
            return err(
                b.file,
                cx.span,
                "`writeHead`'s headers are an object written out at the call, so \
                 that a name it does not have is an error naming it",
            );
        };
        for p in &o.properties {
            let ObjectPropertyKind::ObjectProperty(p) = p else {
                return err(b.file, cx.span, "`writeHead`'s headers are named, not spread");
            };
            let Some(name) = p.key.static_name() else {
                return err(b.file, cx.span, "a header's name has to be written out");
            };
            let key = Operand::Const(Const::Str(b.intern(&name)));
            let (rv, t, r) = b.expr_as(&p.value, &Ty::Str, Repr::F64)?;
            let v = b.materialise(rv, t, r);
            let call = b.rt_call(
                "ts_res_set_header",
                vec![recv.clone(), key, v],
                Ty::Void,
                Repr::Int,
            );
            b.emit(StmtKind::Eval(call));
        }
    }
    // Last, because it reads the headers this call just set: node's head is on
    // the wire by now, so a body whose length nobody declared can only be
    // chunked, and a `content-length` written here counts.
    let call = b.rt_call("ts_res_head_written", vec![recv.clone()], Ty::Void, Repr::Int);
    b.emit(StmtKind::Eval(call));
    Ok((RValue::Use(recv), Ty::ServerResponse, Repr::F64))
}

/// `res.write(chunk)` and `res.end([chunk])`, which take a string or bytes.
///
/// One member each rather than two, because node's is one and the type is what
/// decides: a `Buffer` and a string are the same body written two ways and a
/// handler should not have to spell which.
fn chunk_call<'a>(
    b: &mut Builder<'a>,
    cx: &Cx<'a>,
    e: &'a Expression<'a>,
    recv: Operand,
    as_str: &'static str,
    as_bytes: &'static str,
) -> R<()> {
    let (rv, t, r) = b.expr(e)?;
    let call = match t.inner() {
        Ty::TypedArray(_) => {
            let chunk = b.materialise(rv, t, r);
            b.rt_call(as_bytes, vec![recv, chunk], Ty::Void, Repr::Int)
        }
        _ => {
            let (rv, t, r) = b.convert(rv, t, r, &Ty::Str, Repr::F64);
            let chunk = b.materialise(rv, t, r);
            b.rt_call(as_str, vec![recv, chunk], Ty::Void, Repr::Int)
        }
    };
    let _ = cx;
    b.emit(StmtKind::Eval(call));
    Ok(())
}

/// A one-time listener on one of the response's events, which is what node
/// makes of the callbacks `write`, `end` and `setTimeout` take.
fn once_on<'a>(b: &mut Builder<'a>, cx: &Cx<'a>, recv: &Operand, surface: &str, event: &str, cbe: &'a Expression<'a>) -> R<()> {
    let Some(ev) = crate::api::event::find(surface, event, false) else {
        return err(b.file, cx.span, format!("`{surface}` has no `{event}` event"));
    };
    let want = crate::api::event::listener_ty_built(b.a, ev, &cx.recv_ty);
    let (crv, ct, cr) = b.expr_as(cbe, &want, Repr::F64)?;
    let cb = b.materialise(crv, ct, cr);
    let call = b.rt_call(
        ev.set,
        vec![recv.clone(), cb, Operand::Const(Const::F64(1f64.to_bits())), Operand::Const(Const::ElemOps(Ty::Num))],
        Ty::Void,
        Repr::Int,
    );
    b.emit(StmtKind::Eval(call));
    Ok(())
}

/// The callbacks `write` and `end` take, which node runs in order once the
/// bytes have gone and before `finish`. Nothing goes out here before `end`,
/// so a `write`'s waits with the `end`'s.
fn end_callback<'a>(b: &mut Builder<'a>, recv: &Operand, cbe: &'a Expression<'a>) -> R<()> {
    let want = Ty::Fn(Arc::new(crate::ty::FnTy::new(vec![], Ty::Void)));
    let (crv, ct, cr) = b.expr_as(cbe, &want, Repr::F64)?;
    let cbv = b.materialise(crv, ct, cr);
    let call = b.rt_call("ts_res_end_callback", vec![recv.clone(), cbv], Ty::Void, Repr::Int);
    b.emit(StmtKind::Eval(call));
    Ok(())
}

/// `res.write(chunk[, callback])`; the answer is node's, that the caller may
/// keep writing.
pub fn write<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let recv = cx.receiver(b)?;
    let Some(e) = cx.call.arguments.first().and_then(|a| a.as_expression()) else {
        return err(b.file, cx.span, "`write` needs something to write");
    };
    chunk_call(b, &cx, e, recv.clone(), "ts_res_write", "ts_res_write_bytes")?;
    if let Some(cbe) = cx.call.arguments.get(1).and_then(|a| a.as_expression()) {
        end_callback(b, &recv, cbe)?;
    }
    Ok((RValue::Use(Operand::Const(Const::Bool(true))), Ty::Bool, Repr::Int))
}

/// `res.end([chunk][, callback])`.
///
/// What settles the promise the handler answered with and hands the response
/// back to the machinery `serve` already had. The callback runs before
/// `finish`, as node's does.
pub fn end<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let recv = cx.receiver(b)?;
    let args: Vec<&'a Expression<'a>> = cx.call.arguments.iter().filter_map(|a| a.as_expression()).collect();
    let is_fn = |e: &Expression<'a>| matches!(e, Expression::ArrowFunctionExpression(_) | Expression::FunctionExpression(_));
    let (data, cb) = match args.as_slice() {
        [] => (None, None),
        [one] if is_fn(one) => (None, Some(*one)),
        [one] => (Some(*one), None),
        [d, c] => (Some(*d), Some(*c)),
        _ => return err(b.file, cx.span, "`end` takes at most a chunk and a callback"),
    };
    if let Some(cbe) = cb {
        end_callback(b, &recv, cbe)?;
    }
    match data {
        Some(e) => chunk_call(b, &cx, e, recv.clone(), "ts_res_end_str", "ts_res_end_bytes")?,
        None => {
            let call = b.rt_call("ts_res_end", vec![recv.clone()], Ty::Void, Repr::Int);
            b.emit(StmtKind::Eval(call));
        }
    }
    Ok((RValue::Use(recv), cx.recv_ty.clone(), cx.repr))
}

/// `res.writeEarlyHints({ link: ..., ... })`: each field written out at the
/// call becomes a row of a 103 sent ahead of the response. `link` may be a
/// list, which goes as one row each, as node writes it.
pub fn write_early_hints<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let recv = cx.receiver(b)?;
    let Some(Expression::ObjectExpression(o)) = cx.call.arguments.first().and_then(|a| a.as_expression()).map(|e| e.without_parentheses()) else {
        return err(b.file, cx.span, "`writeEarlyHints` takes its hints as an object written out at the call");
    };
    for p in &o.properties {
        let ObjectPropertyKind::ObjectProperty(p) = p else {
            return err(b.file, cx.span, "`writeEarlyHints`'s hints are named, not spread");
        };
        let Some(name) = p.key.static_name() else {
            return err(b.file, cx.span, "a hint's name has to be written out");
        };
        // `link` is the one the standard names, and node capitalises it;
        // the rest go as written.
        let wire = if name.as_ref() == "link" { "Link".to_string() } else { name.to_string() };
        let key = Operand::Const(Const::Str(b.intern(&wire)));
        let (rv, t, r) = b.expr(&p.value)?;
        let helper = match t.inner() {
            Ty::Array(e) if matches!(e.inner(), Ty::Str) => "ts_res_early_hint_list",
            Ty::Str | Ty::StrLit(_) | Ty::StrSet(_) => "ts_res_early_hint",
            other => {
                return err(b.file, cx.span, format!("a hint is a string or a list of them, and `{name}` is a `{other}`"));
            }
        };
        let v = b.materialise(rv, t, r);
        let call = b.rt_call(helper, vec![recv.clone(), key, v], Ty::Void, Repr::Int);
        b.emit(StmtKind::Eval(call));
    }
    let call = b.rt_call("ts_res_early_hint_end", vec![recv], Ty::Void, Repr::Int);
    b.emit(StmtKind::Eval(call));
    Ok((RValue::Use(Operand::Const(Const::Undef)), Ty::Void, Repr::Int))
}

/// `res.addTrailers({ name: value })`, read where it is written.
pub fn add_trailers<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let recv = cx.receiver(b)?;
    let Some(Expression::ObjectExpression(o)) = cx.call.arguments.first().and_then(|a| a.as_expression()).map(|e| e.without_parentheses()) else {
        return err(b.file, cx.span, "`addTrailers` takes its trailers as an object written out at the call");
    };
    for p in &o.properties {
        let ObjectPropertyKind::ObjectProperty(p) = p else {
            return err(b.file, cx.span, "`addTrailers`'s trailers are named, not spread");
        };
        let Some(name) = p.key.static_name() else {
            return err(b.file, cx.span, "a trailer's name has to be written out");
        };
        let key = Operand::Const(Const::Str(b.intern(&name)));
        let (rv, t, r) = b.expr_as(&p.value, &Ty::Str, Repr::F64)?;
        let v = b.materialise(rv, t, r);
        let call = b.rt_call("ts_res_add_trailer", vec![recv.clone(), key, v], Ty::Void, Repr::Int);
        b.emit(StmtKind::Eval(call));
    }
    Ok((RValue::Use(Operand::Const(Const::Undef)), Ty::Void, Repr::Int))
}

/// `server.setTimeout(ms[, callback])`: `timeout` with the callback a
/// `timeout` listener, which is what node registers it as.
pub fn server_set_timeout<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let recv = cx.receiver(b)?;
    let Some(e) = cx.call.arguments.first().and_then(|a| a.as_expression()) else {
        return err(b.file, cx.span, "`setTimeout` needs a time in milliseconds");
    };
    let (rv, t, r) = b.expr_as(e, &Ty::Num, Repr::F64)?;
    let ms = b.materialise(rv, t, r);
    if let Some(cbe) = cx.call.arguments.get(1).and_then(|a| a.as_expression()) {
        let Some(ev) = crate::api::event::find("http.Server.prototype", "timeout", false) else {
            return err(b.file, cx.span, "`http.Server` has no `timeout` event");
        };
        let want = crate::api::event::listener_ty_built(b.a, ev, &cx.recv_ty);
        let (crv, ct, cr) = b.expr_as(cbe, &want, Repr::F64)?;
        let cb = b.materialise(crv, ct, cr);
        let call = b.rt_call(
            ev.set,
            vec![recv.clone(), cb, Operand::Const(Const::F64(0f64.to_bits())), Operand::Const(Const::ElemOps(Ty::Num))],
            Ty::Void,
            Repr::Int,
        );
        b.emit(StmtKind::Eval(call));
    }
    let call = b.rt_call("ts_http_set_timeout", vec![recv.clone(), ms], Ty::Void, Repr::Int);
    b.emit(StmtKind::Eval(call));
    Ok((RValue::Use(recv), cx.recv_ty.clone(), cx.repr))
}

/// `req.setTimeout(ms[, callback])` on a server's message, which is the
/// connection's idle time and node sets on the socket: the same call.
pub fn msg_set_timeout<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let recv = cx.receiver(b)?;
    let Some(e) = cx.call.arguments.first().and_then(|a| a.as_expression()) else {
        return err(b.file, cx.span, "`setTimeout` needs a time in milliseconds");
    };
    let (rv, t, r) = b.expr_as(e, &Ty::Num, Repr::F64)?;
    let ms = b.materialise(rv, t, r);
    let sock = b.rt_call("ts_msg_socket", vec![recv.clone()], Ty::NetSocket, Repr::F64);
    let sock = b.into_temp(sock, Ty::NetSocket, Repr::F64);
    if let Some(cbe) = cx.call.arguments.get(1).and_then(|a| a.as_expression()) {
        let Some(ev) = crate::api::event::find("net.Socket.prototype", "timeout", false) else {
            return err(b.file, cx.span, "`net.Socket` has no `timeout` event");
        };
        let want = crate::api::event::listener_ty_built(b.a, ev, &Ty::NetSocket);
        let (crv, ct, cr) = b.expr_as(cbe, &want, Repr::F64)?;
        let cb = b.materialise(crv, ct, cr);
        let call = b.rt_call(
            ev.set,
            vec![sock.clone(), cb, Operand::Const(Const::F64(1f64.to_bits())), Operand::Const(Const::ElemOps(Ty::Num))],
            Ty::Void,
            Repr::Int,
        );
        b.emit(StmtKind::Eval(call));
    }
    let call = b.rt_call("ts_socket_set_timeout", vec![sock, ms], Ty::Void, Repr::Int);
    b.emit(StmtKind::Eval(call));
    Ok((RValue::Use(recv), cx.recv_ty.clone(), cx.repr))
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
