//! `fetch`, and the `init` object read where it is written.
//!
//! The header set is built at the call rather than handed over as a value,
//! which is the same decision `Response`'s init made: the names are literals,
//! so what crosses into the runtime is one `append` each and a `Headers` the
//! client can walk in the order the program wrote. An object computed
//! elsewhere would have to be laid out and read at run time, and a `headers`
//! silently ignored is a request that is not the one the program asked for.
//!
//! `method` and `body` are ordinary expressions, so both may be computed. What
//! may not be is the *name* of an option: `fetch(u, { metod: "POST" })` is an
//! error naming the key rather than a `GET` nobody meant.
//!
//! An init that is not written out, one held in a variable or built beside
//! the call, is a value of a layout, and `request_made` reads the members the
//! standard names off it as the program runs: the request is made from its
//! input and each member applied to it, which is `new Request(input, init)`
//! and the first step of `fetch(input, init)` alike.

use std::sync::Arc;
use super::super::*;
use super::Cx;

/// `fetch(input, init?)`.
pub fn fetch<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let Some(input) = cx.call.arguments.first().and_then(|a| a.as_expression()) else {
        return err(b.file, cx.span, "`fetch` needs something to fetch");
    };
    // A `URL` is what node takes beside a string, and its `href` is what the
    // request is made to. Anything else is a type error the signature already
    // gave.
    let (rv, ty, repr) = b.expr(input)?;
    let init = cx.call.arguments.get(1).and_then(|a| a.as_expression());
    // An input that is one of several things, or an init held in a value:
    // the request is made as `new Request(input, init)` makes it, which is
    // the standard's own first step, and sent as a `Request` is.
    if matches!(ty.inner(), Ty::Sum(_)) || init.is_some_and(read_as_value) {
        let input = b.materialise(rv, ty.clone(), repr);
        let req = request_made(b, input, &ty, init, cx.span, "fetch")?;
        let out = Ty::Promise(Arc::new(Ty::Response));
        let rv = b.rt_call(
            "ts_fetch_request",
            vec![req, Operand::Const(Const::Int(-1)), Operand::Const(Const::Undef)],
            out.clone(),
            Repr::F64,
        );
        return Ok((rv, out, Repr::F64));
    }
    // A `Request` the program built rather than an init written at the call.
    // Everything the request carries is read off it, which is why this is one
    // helper rather than a second client.
    if ty.inner() == &Ty::Request {
        let req = b.materialise(rv, ty, repr);
        let init = read_init(b, cx.span, init, "fetch")?;
        if init.describes_message {
            return err(
                b.file,
                cx.span,
                "a `Request` already carries its method, headers and body: an \
                 init beside one may only name `redirect` and `signal`",
            );
        }
        let out = Ty::Promise(Arc::new(Ty::Response));
        // The request's own `redirect` and `signal` where the init gave
        // neither, which the runtime reads off it for a `-1` and a null.
        let follow = if init.redirect_given { init.follow } else { Operand::Const(Const::Int(-1)) };
        let rv = b.rt_call(
            "ts_fetch_request",
            vec![req, follow, init.signal],
            out.clone(),
            Repr::F64,
        );
        return Ok((rv, out, Repr::F64));
    }
    let url = match ty.inner() {
        Ty::Url => {
            let u = b.materialise(rv, ty, repr);
            let rv = b.rt_call("ts_url_href", vec![u], Ty::Str, Repr::F64);
            b.into_temp(rv, Ty::Str, Repr::F64)
        }
        _ => {
            let (rv, ty, repr) = b.convert(rv, ty, repr, &Ty::Str, Repr::F64);
            b.materialise(rv, ty, repr)
        }
    };

    let init = read_init(b, cx.span, init, "fetch")?;

    let out = Ty::Promise(Arc::new(Ty::Response));
    let rv = b.rt_call(
        "ts_fetch",
        vec![
            url,
            init.method,
            init.headers,
            init.body_str,
            init.body_bytes,
            init.body_stream,
            init.follow,
            Operand::Const(Const::Bool(init.form)),
            init.signal,
        ],
        out.clone(),
        Repr::F64,
    );
    Ok((rv, out, Repr::F64))
}

/// What an init came to, each already a value the helper takes.
///
/// Three body slots because a body is one of three things at run time and the
/// runtime should not have to ask which: a string, some bytes, or a stream it
/// pulls a chunk at a time. Two of the three are always absent.
struct Init {
    method: Operand,
    headers: Operand,
    body_str: Operand,
    body_bytes: Operand,
    body_stream: Operand,
    follow: Operand,
    signal: Operand,
    /// Whether the body came from a `URLSearchParams`, which is the one kind
    /// that carries a media type of its own.
    form: bool,
    /// Whether the init named anything a `Request` already carries. Comparing
    /// the values cannot answer it: `method: "GET"` is the default written out
    /// and is indistinguishable from the default itself.
    describes_message: bool,
    /// The boundary a `FormData` body was encoded under, whose media type
    /// goes on the head where the program set none.
    multipart: Option<Operand>,
    /// `cache`, `credentials`, `mode`, `referrerPolicy` and `priority`, each
    /// the word written out, and `keepalive`, `referrer` and `integrity`:
    /// a `Request` keeps them and `fetch` has no use for them, which is
    /// node's too outside a browser.
    words: Vec<(i64, Operand)>,
    keepalive: Option<Operand>,
    referrer: Option<Operand>,
    integrity: Option<Operand>,
    /// Whether `redirect` was written at all, so `fetch(request)` can tell
    /// the request's own from the init's.
    redirect_given: bool,
    /// Whether a streaming body was written without `duplex: "half"`, which
    /// node refuses. Reported at the end so the message names the option
    /// rather than the body.
    duplex: bool,
    stream_body: bool,
}

fn read_init<'a>(
    b: &mut Builder<'a>,
    span: Span,
    init: Option<&'a Expression<'a>>,
    what: &str,
) -> R<Init> {
    let get = b.intern("GET");
    let mut out = Init {
        method: Operand::Const(Const::Str(get)),
        headers: Operand::Const(Const::Undef),
        body_str: Operand::Const(Const::Undef),
        body_bytes: Operand::Const(Const::Undef),
        body_stream: Operand::Const(Const::Undef),
        follow: Operand::Const(Const::Int(1)),
        signal: Operand::Const(Const::Undef),
        form: false,
        describes_message: false,
        multipart: None,
        words: Vec::new(),
        keepalive: None,
        referrer: None,
        integrity: None,
        redirect_given: false,
        duplex: false,
        stream_body: false,
    };
    let Some(e) = init else { return Ok(out) };
    let Expression::ObjectExpression(o) = e.without_parentheses() else {
        return err(
            b.file,
            span,
            format!(
                "`{what}` takes its options written out at the call, as \
                 `{{ method, headers, body }}`"
            ),
        );
    };
    for p in &o.properties {
        let ObjectPropertyKind::ObjectProperty(p) = p else {
            return err(b.file, span, format!("`{what}`'s options are named, not spread"));
        };
        let Some(name) = p.key.static_name() else {
            return err(b.file, span, format!("a `{what}` option's name has to be written out"));
        };
        match name.as_ref() {
            "method" => {
                let (rv, t, r) = b.expr_as(&p.value, &Ty::Str, Repr::F64)?;
                out.method = b.materialise(rv, t, r);
                out.describes_message = true;
            }
            "headers" => {
                out.headers = read_headers(b, span, &p.value, what)?;
                out.describes_message = true;
            }
            // An `AbortSignal`, which a request in flight is told about rather
            // than bound to: it is a chain of promise continuations and has no
            // frame to cancel. What it rejects with is the reason the program
            // gave `abort`, which this compiler requires for the reason
            // `infer/call.rs` gives.
            "signal" => {
                let (rv, t, r) = b.expr(&p.value)?;
                if t.inner() != &Ty::Signal {
                    return err(
                        b.file,
                        span,
                        format!("`signal` is an `AbortSignal`, and this is a `{t}`"),
                    );
                }
                out.signal = b.materialise(rv, t, r);
            }
            // The standard calls this extracting a body, and what it extracts
            // is bytes plus a media type that depends on what it came from. The
            // type decides here, so the runtime is handed one of three things
            // and never asks which.
            "body" => {
                out.describes_message = true;
                let (rv, t, r) = b.expr(&p.value)?;
                match t.inner() {
                    Ty::TypedArray(_) => {
                        out.body_bytes = b.materialise(rv, t, r);
                    }
                    // The bytes under the object that owns them. A view over
                    // the whole of it is what a `BufferSource` body is, and it
                    // carries no media type, exactly as a typed array does not.
                    Ty::ArrayBuffer => {
                        let buf = b.materialise(rv, t, r);
                        let rv = b.rt_call(
                            "ts_buffer_view",
                            vec![
                                buf,
                                Operand::Const(Const::Int(1)),
                                Operand::Const(Const::F64(0f64.to_bits())),
                                Operand::Const(Const::F64(0f64.to_bits())),
                                Operand::Const(Const::Int(0)),
                            ],
                            Ty::TypedArray(crate::ty::Prim::U8),
                            Repr::F64,
                        );
                        out.body_bytes =
                            b.into_temp(rv, Ty::TypedArray(crate::ty::Prim::U8), Repr::F64);
                    }
                    // Serialised, and it brings its own media type with it. The
                    // header goes on here rather than in the runtime because
                    // this is where what the body was is still known.
                    Ty::SearchParams => {
                        let ps = b.materialise(rv, t, r);
                        let rv = b.rt_call("ts_params_to_string", vec![ps], Ty::Str, Repr::F64);
                        out.body_str = b.into_temp(rv, Ty::Str, Repr::F64);
                        out.form = true;
                    }
                    // Pulled a chunk at a time and framed as it goes, which is
                    // what makes a large upload not a large allocation.
                    Ty::ReadableStream(_) => {
                        out.body_stream = b.materialise(rv, t, r);
                        out.stream_body = true;
                    }
                    // Encoded as undici encodes it, under a boundary made for
                    // this body, which the media type carries; the type goes
                    // on the head after the loop, where the program's own
                    // headers are known.
                    Ty::FormData(_) => {
                        let fd = b.materialise(rv, t, r);
                        let rv = b.rt_call("ts_formdata_boundary", vec![], Ty::Str, Repr::F64);
                        let boundary = b.into_temp(rv, Ty::Str, Repr::F64);
                        let rv = b.rt_call(
                            "ts_formdata_encode",
                            vec![fd, boundary.clone()],
                            Ty::TypedArray(crate::ty::Prim::U8),
                            Repr::F64,
                        );
                        out.body_bytes = b.into_temp(rv, Ty::TypedArray(crate::ty::Prim::U8), Repr::F64);
                        out.multipart = Some(boundary);
                    }
                    _ => {
                        let (rv, t, r) = b.convert(rv, t, r, &Ty::Str, Repr::F64);
                        out.body_str = b.materialise(rv, t, r);
                    }
                }
            }
            // Node refuses a streaming body without it, on the reasoning that
            // a program sending one has to say it is not going to read the
            // response first. It is checked and not otherwise used.
            "duplex" => {
                let Some(word) = literal_word(&p.value) else {
                    return err(b.file, span, "`duplex` is `half`, written out");
                };
                if word != "half" {
                    return err(
                        b.file,
                        span,
                        format!("`duplex` here is `half`, and this is `{word}`"),
                    );
                }
                out.duplex = true;
            }
            // Node's three: `follow`, `manual`, which hands the redirect back
            // as the response it was, and `error`, which fails the request
            // the moment a redirect's head arrives.
            "redirect" => {
                let Some(word) = literal_word(&p.value) else {
                    return err(
                        b.file,
                        span,
                        "`redirect` is one of `follow`, `manual` and `error`, written out",
                    );
                };
                out.redirect_given = true;
                match word.as_str() {
                    "follow" => out.follow = Operand::Const(Const::Int(1)),
                    "manual" => out.follow = Operand::Const(Const::Int(0)),
                    "error" => out.follow = Operand::Const(Const::Int(2)),
                    other => {
                        return err(
                            b.file,
                            span,
                            format!("`redirect` is `follow`, `manual` or `error`, and this is `{other}`"),
                        )
                    }
                }
            }
            // The standard's policy fields, each one word out of its list,
            // checked here so a misspelling is an error rather than a request
            // that quietly means something else.
            "cache" | "credentials" | "mode" | "referrerPolicy" | "priority" => {
                let Some(word) = literal_word(&p.value) else {
                    return err(b.file, span, format!("`{}` is one of the standard's words, written out", name));
                };
                let (which, allowed): (i64, &[&str]) = match name.as_ref() {
                    "cache" => (0, &["default", "no-store", "reload", "no-cache", "force-cache", "only-if-cached"]),
                    "credentials" => (1, &["same-origin", "omit", "include"]),
                    "mode" => (2, &["cors", "no-cors", "same-origin", "navigate"]),
                    "referrerPolicy" => (3, &["", "no-referrer", "no-referrer-when-downgrade", "same-origin", "origin", "strict-origin", "origin-when-cross-origin", "strict-origin-when-cross-origin", "unsafe-url"]),
                    _ => (4, &["auto", "high", "low"]),
                };
                if !allowed.contains(&word.as_str()) {
                    return err(b.file, span, format!("`{}` is one of {}, and this is `{word}`", name, allowed.iter().map(|w| format!("`{w}`")).collect::<Vec<_>>().join(", ")));
                }
                let w = b.intern(&word);
                out.words.push((which, Operand::Const(Const::Str(w))));
            }
            "keepalive" => {
                let (rv, t, r) = b.expr_as(&p.value, &Ty::Bool, Repr::Int)?;
                out.keepalive = Some(b.materialise(rv, t, r));
            }
            "referrer" | "integrity" => {
                let (rv, t, r) = b.expr_as(&p.value, &Ty::Str, Repr::F64)?;
                let v = b.materialise(rv, t, r);
                if name.as_ref() == "referrer" { out.referrer = Some(v); } else { out.integrity = Some(v); }
            }
            other => {
                return err(
                    b.file,
                    span,
                    format!(
                        "`{what}` here reads `method`, `headers`, `body`, \
                         `redirect`, `duplex`, `signal`, `cache`, `credentials`, \
                         `mode`, `referrer`, `referrerPolicy`, `integrity`, \
                         `keepalive` and `priority`, and this object has a `{other}`"
                    ),
                )
            }
        }
    }
    if out.stream_body && !out.duplex {
        return err(
            b.file,
            span,
            "a body that is a stream needs `duplex: \"half\"` beside it, which is \
             what node asks for: sending one means not reading the response first",
        );
    }
    if let Some(boundary) = out.multipart.take() {
        if matches!(out.headers, Operand::Const(Const::Undef)) {
            let rv = b.rt_call("ts_headers_new", vec![], Ty::Headers, Repr::F64);
            out.headers = b.into_temp(rv, Ty::Headers, Repr::F64);
        }
        let call = b.rt_call(
            "ts_formdata_content_type",
            vec![out.headers.clone(), boundary],
            Ty::Void,
            Repr::Int,
        );
        b.emit(StmtKind::Eval(call));
    }
    Ok(out)
}

fn read_headers<'a>(
    b: &mut Builder<'a>,
    span: Span,
    e: &'a Expression<'a>,
    what: &str,
) -> R<Operand> {
    b.header_set(e, span, what)
}

/// A string literal, for the options whose value is one of a named set.
fn literal_word(e: &Expression<'_>) -> Option<String> {
    match e.without_parentheses() {
        Expression::StringLiteral(s) => Some(s.value.to_string()),
        _ => None,
    }
}

/// `Response.json(value, init?)`.
///
/// The stringify is emitted where the call is, walking the argument's type
/// rather than a value, which is what the writer in `lower/json.rs` already
/// does and why this is a lowering rather than a helper: a `Response.json`
/// that took a value at run time would need the second walk the compiler
/// exists to avoid.
pub fn response_json<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let Some(value) = cx.call.arguments.first().and_then(|a| a.as_expression()) else {
        return err(b.file, cx.span, "`Response.json` needs a value");
    };
    let (rv, _, _) = b.json_stringify_of(value, None, None, cx.span, false)?;
    let text = b.into_temp(rv, Ty::Str, Repr::F64);
    let rv = b.rt_call("ts_response_new", vec![text], Ty::Response, Repr::F64);
    let res = b.into_temp(rv, Ty::Response, Repr::F64);
    // `application/json` rather than the `text/plain` a string body would have
    // carried, which is the one thing this adds over writing the two calls out.
    let name = b.intern("content-type");
    let value = b.intern("application/json");
    let hs = b.rt_call("ts_msg_headers", vec![res.clone()], Ty::Headers, Repr::F64);
    let hs = b.into_temp(hs, Ty::Headers, Repr::F64);
    let call = b.rt_call(
        "ts_headers_set",
        vec![hs, Operand::Const(Const::Str(name)), Operand::Const(Const::Str(value))],
        Ty::Void,
        Repr::Int,
    );
    b.emit(StmtKind::Eval(call));
    // The init is the same `{ status, headers }` a constructed response takes,
    // and it is applied after so that a program naming its own type keeps it.
    if let Some(init) = cx.call.arguments.get(1).and_then(|a| a.as_expression()) {
        b.response_init(&res, init)?;
    }
    Ok((RValue::Use(res), Ty::Response, Repr::F64))
}

/// `new Request(url, init)`.
///
/// The same init `fetch` reads, so the two cannot disagree about what a body is
/// or which media type it carries. What a request being *built* has no use for
/// is refused by name: `redirect`, `duplex` and `signal` describe a request
/// being made, and a `Request` object is not one.
pub fn request_new<'a>(
    b: &mut Builder<'a>,
    n: &'a NewExpression<'a>,
) -> R<(RValue, Ty, Repr)> {
    let Some(input) = n.arguments.first().and_then(|a| a.as_expression()) else {
        return err(b.file, n.span, "`new Request` needs a URL");
    };
    let (rv, ty, repr) = b.expr(input)?;
    let init = n.arguments.get(1).and_then(|a| a.as_expression());
    // Another `Request` as the input, an input that is one of several
    // things, or an init held in a value: each member is applied to a
    // request made from the input, where the path below builds one whole.
    if matches!(ty.inner(), Ty::Request | Ty::Sum(_)) || init.is_some_and(read_as_value) {
        let input = b.materialise(rv, ty.clone(), repr);
        let req = request_made(b, input, &ty, init, n.span, "new Request")?;
        return Ok((RValue::Use(req), Ty::Request, Repr::F64));
    }
    let url = match ty.inner() {
        Ty::Url => {
            let u = b.materialise(rv, ty, repr);
            let rv = b.rt_call("ts_url_href", vec![u], Ty::Str, Repr::F64);
            b.into_temp(rv, Ty::Str, Repr::F64)
        }
        _ => {
            let (rv, ty, repr) = b.convert(rv, ty, repr, &Ty::Str, Repr::F64);
            b.materialise(rv, ty, repr)
        }
    };
    let init = read_init(b, n.span, init, "new Request")?;
    if init.stream_body {
        return err(
            b.file,
            n.span,
            "a `Request` holds its body, and a stream is read once: give the \
             stream to `fetch` instead",
        );
    }
    let rv = b.rt_call(
        "ts_request_new",
        vec![
            url,
            init.method,
            init.headers,
            init.body_str,
            init.body_bytes,
            Operand::Const(Const::Bool(init.form)),
        ],
        Ty::Request,
        Repr::F64,
    );
    let req = b.into_temp(rv, Ty::Request, Repr::F64);
    // What a request keeps for the `fetch` that sends it, and what it only
    // answers back: each is one call where the init gave it.
    let apply = |b: &mut Builder<'a>, helper: &'static str, mut extra: Vec<Operand>| {
        let mut argv = vec![req.clone()];
        argv.append(&mut extra);
        let call = b.rt_call(helper, argv, Ty::Void, Repr::Int);
        b.emit(StmtKind::Eval(call));
    };
    if init.redirect_given { apply(b, "ts_request_set_redirect", vec![init.follow.clone()]); }
    if !matches!(init.signal, Operand::Const(Const::Undef)) { apply(b, "ts_request_set_signal", vec![init.signal.clone()]); }
    for (which, word) in &init.words { apply(b, "ts_request_set_word", vec![Operand::Const(Const::Int(*which)), word.clone()]); }
    if let Some(v) = &init.keepalive { apply(b, "ts_request_set_keepalive", vec![v.clone()]); }
    if let Some(v) = &init.referrer { apply(b, "ts_request_set_referrer", vec![v.clone()]); }
    if let Some(v) = &init.integrity { apply(b, "ts_request_set_integrity", vec![v.clone()]); }
    Ok((RValue::Use(req), Ty::Request, Repr::F64))
}

/// `new Request(input, init)` in general: a request made from its input, a
/// string, a `URL` or another `Request`, with each member of the init
/// applied to it and the checks that need all of them made at the end.
///
/// The init is read a member at a time either way. Written out at the call
/// its properties are the members; held in a value they are the properties of
/// its layout, each `undefined` where the value left it out, which the
/// runtime reads as a member the init does not have.
fn request_made<'a>(
    b: &mut Builder<'a>,
    input: Operand,
    ty: &Ty,
    init: Option<&'a Expression<'a>>,
    span: Span,
    what: &str,
) -> R<Operand> {
    // The request it was made from, where the input was one: what its body
    // moves out of when the init brings none.
    let from = b.temp(Ty::Request.opt(), Repr::F64);
    b.emit(StmtKind::Assign(Place::Local(from), RValue::Use(Operand::Const(Const::Undef))));
    let (rv, _, _) = request_of_input(b, input, ty.inner(), from, span, what)?;
    let req = b.into_temp(rv, Ty::Request, Repr::F64);
    if let Some(init) = init {
        let mut members: Vec<(String, Operand, Ty)> = Vec::new();
        if let Some(o) = super::http::written_out(init) {
            for p in &o.properties {
                let ObjectPropertyKind::ObjectProperty(p) = p else { continue };
                let Some(name) = p.key.static_name() else { continue };
                if !REQUEST_MEMBERS.contains(&name.as_ref()) {
                    return err(b.file, span, unread_member(what, &name));
                }
                let (rv, t, r) = b.expr(&p.value)?;
                let (rv, _, _) = b.convert(rv, t.clone(), r, &t, Repr::F64);
                members.push((name.to_string(), b.materialise(rv, t.clone(), Repr::F64), t));
            }
            apply_members(b, &req, members, span, what)?;
        } else {
            if dispatcher_written(b, init) {
                return err(b.file, span, dispatcher_set(what));
            }
            let (rv, t, r) = b.expr(init)?;
            let value = b.materialise(rv, t.clone(), r);
            // A `Request` is an init too, its members read off it the way a
            // layout's are.
            if !matches!(t.inner(), Ty::Shape(_) | Ty::Iface(_) | Ty::Undef | Ty::Void | Ty::Request) || t.nullish().is_some_and(|n| n.null) {
                return err(b.file, span, format!("`{what}`'s init is an object, and this is a `{}`", b.a.show(&t)));
            }
            b.where_present(value, &t, |b, value, held| {
                for name in REQUEST_MEMBERS {
                    // A `Request`'s body is its stream, which the new request
                    // takes over as one made from the request takes it, so the
                    // init is where the body moves out of.
                    if *held == Ty::Request && name == "body" {
                        b.emit(StmtKind::Assign(Place::Local(from), RValue::Use(value.clone())));
                        continue;
                    }
                    if let Some((v, t)) = b.init_member(&value, held, name, span)? {
                        members.push((name.to_string(), v, t));
                    }
                }
                // A view declares what the platform's init does, which has
                // no `dispatcher`; the value under it may still carry one,
                // and that value is what is asked.
                if let Ty::Iface(view) = held
                    && !members.iter().any(|(name, _, _)| name == "dispatcher")
                {
                    let set = b.view_member_present(value.clone(), *view, "dispatcher");
                    let absent = b.into_temp(RValue::Unary(UnOp::Not, set), Ty::Bool, Repr::Int);
                    b.eval("ts_request_init_dispatcher", vec![absent]);
                }
                apply_members(b, &req, members, span, what)
            })?;
        }
    }
    b.eval("ts_request_init_done", vec![req.clone(), Operand::Copy(Place::Local(from))]);
    Ok(req)
}

/// Whether an init is read a member at a time as the program runs: one held
/// in a value, and one written out that names undici's `dispatcher`, whose
/// answer is whether it was set.
fn read_as_value(init: &Expression<'_>) -> bool {
    match super::http::written_out(init) {
        Some(o) => o.properties.iter().any(|p| {
            matches!(p, ObjectPropertyKind::ObjectProperty(p) if p.key.static_name().is_some_and(|n| n == "dispatcher"))
        }),
        None => true,
    }
}

/// What an init may say, in the order the members are applied: the method
/// and the headers before the body, whose media type goes on only where the
/// headers named none.
const REQUEST_MEMBERS: [&str; 16] = [
    "method", "headers", "body", "signal", "redirect", "cache", "credentials", "mode",
    "referrerPolicy", "priority", "keepalive", "referrer", "integrity", "duplex", "window",
    "dispatcher",
];

fn unread_member(what: &str, name: &str) -> String {
    format!(
        "`{what}` here reads `method`, `headers`, `body`, `redirect`, `duplex`, `signal`, \
         `cache`, `credentials`, `mode`, `referrer`, `referrerPolicy`, `integrity`, \
         `keepalive` and `priority`, and this object has a `{name}`"
    )
}

fn request_of_input<'a>(
    b: &mut Builder<'a>,
    input: Operand,
    held: &Ty,
    from: LocalId,
    span: Span,
    what: &str,
) -> R<(RValue, Ty, Repr)> {
    let made = |b: &mut Builder<'a>, url: Operand| {
        let undef = || Operand::Const(Const::Undef);
        let args = vec![url, undef(), undef(), undef(), undef(), Operand::Const(Const::Bool(false))];
        Ok((b.rt_call("ts_request_new", args, Ty::Request, Repr::F64), Ty::Request, Repr::F64))
    };
    match held {
        Ty::Str | Ty::StrLit(_) | Ty::StrSet(_) => made(b, input),
        Ty::Url => {
            let rv = b.rt_call("ts_url_href", vec![input], Ty::Str, Repr::F64);
            let href = b.into_temp(rv, Ty::Str, Repr::F64);
            made(b, href)
        }
        Ty::Request => {
            b.emit(StmtKind::Assign(Place::Local(from), RValue::Use(input.clone())));
            Ok((b.rt_call("ts_request_from", vec![input], Ty::Request, Repr::F64), Ty::Request, Repr::F64))
        }
        sum @ Ty::Sum(_) => b.dispatch_members(input, sum, Ty::Request, Repr::F64, span, |b, member, held| {
            request_of_input(b, member, &held, from, span, what)
        }),
        other => err(
            b.file,
            span,
            format!("`{what}` takes a string, a `URL` or a `Request`, and this is a `{}`", b.a.show(other)),
        ),
    }
}

fn apply_members<'a>(
    b: &mut Builder<'a>,
    req: &Operand,
    members: Vec<(String, Operand, Ty)>,
    span: Span,
    what: &str,
) -> R<()> {
    for name in REQUEST_MEMBERS {
        for (given, value, ty) in &members {
            if given == name {
                apply_member(b, req, name, value.clone(), ty, span, what)?;
            }
        }
    }
    Ok(())
}

/// One member of an init applied to the request. A member that may be
/// `undefined` goes over as the null pointer `undefined` is, which every
/// helper here reads as the init not having said.
fn apply_member<'a>(
    b: &mut Builder<'a>,
    req: &Operand,
    name: &str,
    value: Operand,
    ty: &Ty,
    span: Span,
    what: &str,
) -> R<()> {
    let held = ty.inner();
    if matches!(held, Ty::Undef | Ty::Void) {
        return Ok(());
    }
    let nullable = ty.nullish().is_some_and(|n| n.null);
    let wrong = |b: &Builder<'a>, wants: &str| {
        err(b.file, span, format!("`{name}` in the init `{what}` takes is {wants}, and this is a `{}`", b.a.show(ty)))
    };
    let word = |name: &str| match name {
        "cache" => 0,
        "credentials" => 1,
        "mode" => 2,
        "referrerPolicy" => 3,
        _ => 4,
    };
    match name {
        "method" | "redirect" | "referrer" | "integrity" | "cache" | "credentials" | "mode" | "referrerPolicy" | "priority" => {
            if !held.is_str() || nullable {
                return wrong(b, "a string");
            }
            match name {
                "method" => b.eval("ts_request_init_method", vec![req.clone(), value]),
                "redirect" => b.eval("ts_request_init_redirect", vec![req.clone(), value]),
                "referrer" => b.eval("ts_request_init_referrer", vec![req.clone(), value]),
                "integrity" => b.eval("ts_request_init_integrity", vec![req.clone(), value]),
                _ => b.eval("ts_request_init_word", vec![req.clone(), Operand::Const(Const::Int(word(name))), value]),
            }
        }
        "headers" => {
            if !b.a.fills_headers(ty) {
                return wrong(b, "a `Headers`, a record of strings, an array of `[name, value]` pairs or an object of strings");
            }
            b.where_present(value, ty, |b, value, held| {
                let rv = b.rt_call("ts_headers_new", vec![], Ty::Headers, Repr::F64);
                let filled = b.into_temp(rv, Ty::Headers, Repr::F64);
                b.fill_headers(&filled, value, held, span, what)?;
                b.eval("ts_request_init_headers", vec![req.clone(), filled]);
                Ok(())
            })?;
        }
        "body" => {
            if let Some(member) = b.a.body_misfit(ty) {
                return wrong(b, &format!("a body, which a `{}` is not", b.a.show(&member)));
            }
            if matches!(held, Ty::ReadableStream(_)) {
                return err(
                    b.file,
                    span,
                    "a `Request` holds its body, and a stream is read once: give the \
                     stream to `fetch` instead, in an init written out at the call",
                );
            }
            b.where_present(value, ty, |b, value, held| request_body(b, req, value, held, span))?;
        }
        "signal" => {
            if !matches!(held, Ty::Signal | Ty::Null) {
                return wrong(b, "an `AbortSignal` or `null`");
            }
            b.eval("ts_request_init_signal", vec![req.clone(), value]);
        }
        "keepalive" => {
            if !held.is_bool() || nullable {
                return wrong(b, "a boolean");
            }
            let absent = b.is_undefined(value.clone(), ty);
            let on = b.truthy(value, ty);
            b.eval("ts_request_init_keepalive", vec![req.clone(), absent, on]);
        }
        // Node asks for it beside a body that is a stream, which a `Request`
        // here does not hold, so the word is checked and has nothing to do.
        "duplex" => {
            if !held.is_str() || nullable {
                return wrong(b, "`\"half\"`");
            }
            b.eval("ts_request_init_duplex", vec![value]);
        }
        "window" => {
            if *held != Ty::Null {
                return wrong(b, "`null`");
            }
        }
        // undici's own member, the agent a request goes out through. One
        // that cannot be `undefined` is refused here, and one that may be is
        // asked as the program runs, since ignoring one that was set would
        // send the request some other way than the program said.
        "dispatcher" => {
            if !may_be_absent(b, ty) {
                return err(b.file, span, dispatcher_set(what));
            }
            let absent = b.is_nullish(value, ty);
            b.eval("ts_request_init_dispatcher", vec![absent]);
        }
        _ => {}
    }
    Ok(())
}

/// Whether a value of this type may be `undefined` or `null`, which for a
/// `dispatcher` is not having one.
fn may_be_absent(b: &Builder<'_>, ty: &Ty) -> bool {
    match ty.inner() {
        Ty::Unknown | Ty::Any | Ty::Null | Ty::Undef | Ty::Void => true,
        sum @ Ty::Sum(_) => {
            b.a.tagged_members(sum).is_some_and(|members| members.iter().any(|m| matches!(m, Ty::Undef | Ty::Null)))
        }
        _ => ty.nullish().is_some(),
    }
}

fn dispatcher_set(what: &str) -> String {
    format!(
        "`{what}` sends through the runtime's own client, so a `dispatcher` in its init \
         is not built: leave it out, or `undefined`"
    )
}

/// A `dispatcher` written into an init asserted to be one, `{ ...init,
/// dispatcher } as RequestInit`, where the value cannot be absent: known to
/// be set while compiling, so refused here rather than as the program runs.
fn dispatcher_written(b: &Builder<'_>, init: &Expression<'_>) -> bool {
    let mut e = init.without_parentheses();
    loop {
        e = match e {
            Expression::TSAsExpression(a) => a.expression.without_parentheses(),
            Expression::TSSatisfiesExpression(a) => a.expression.without_parentheses(),
            Expression::TSNonNullExpression(a) => a.expression.without_parentheses(),
            _ => break,
        };
    }
    let Expression::ObjectExpression(o) = e else { return false };
    o.properties.iter().any(|p| {
        matches!(p, ObjectPropertyKind::ObjectProperty(p)
            if p.key.static_name().is_some_and(|n| n == "dispatcher")
                && !may_be_absent(b, &b.node_ty(p.value.node_id())))
    })
}

/// A body out of an init, whichever kind the type or the tag says, given to
/// the request with the media type that kind brings.
fn request_body<'a>(b: &mut Builder<'a>, req: &Operand, value: Operand, held: &Ty, span: Span) -> R<()> {
    let undef = || Operand::Const(Const::Undef);
    let plain = || Operand::Const(Const::Bool(false));
    match held {
        Ty::Str | Ty::StrLit(_) | Ty::StrSet(_) => {
            b.eval("ts_request_init_body", vec![req.clone(), value, undef(), plain()]);
        }
        Ty::TypedArray(_) => b.eval("ts_request_init_body", vec![req.clone(), undef(), value, plain()]),
        Ty::ArrayBuffer => {
            let bytes = b.buffer_bytes(value, None);
            b.eval("ts_request_init_body", vec![req.clone(), undef(), bytes, plain()]);
        }
        Ty::Shape(layout) | Ty::Iface(layout) if b.a.is_buffer_view(*layout) => {
            let bytes = b.view_bytes(&value, held, span)?;
            b.eval("ts_request_init_body", vec![req.clone(), undef(), bytes, plain()]);
        }
        Ty::SearchParams => {
            let rv = b.rt_call("ts_params_to_string", vec![value], Ty::Str, Repr::F64);
            let text = b.into_temp(rv, Ty::Str, Repr::F64);
            b.eval("ts_request_init_body", vec![req.clone(), text, undef(), Operand::Const(Const::Bool(true))]);
        }
        Ty::FormData(_) => {
            let rv = b.rt_call("ts_formdata_boundary", vec![], Ty::Str, Repr::F64);
            let boundary = b.into_temp(rv, Ty::Str, Repr::F64);
            let bytes_ty = Ty::TypedArray(crate::ty::Prim::U8);
            let rv = b.rt_call("ts_formdata_encode", vec![value, boundary.clone()], bytes_ty.clone(), Repr::F64);
            let bytes = b.into_temp(rv, bytes_ty, Repr::F64);
            b.eval("ts_request_init_body", vec![req.clone(), undef(), bytes, plain()]);
            let rv = b.rt_call("ts_msg_headers", vec![req.clone()], Ty::Headers, Repr::F64);
            let hs = b.into_temp(rv, Ty::Headers, Repr::F64);
            b.eval("ts_formdata_content_type", vec![hs, boundary]);
        }
        Ty::Blob => b.eval("ts_request_init_blob", vec![req.clone(), value]),
        // Known to be one only as the program runs, which is where it is
        // refused: a request keeps its body and a stream is read once.
        Ty::ReadableStream(_) => b.eval("ts_request_init_stream", vec![value]),
        sum @ Ty::Sum(_) => {
            b.dispatch_members(value, sum, Ty::Void, Repr::Int, span, |b, member, held| {
                request_body(b, req, member, &held, span)?;
                Ok((RValue::Use(Operand::Const(Const::Undef)), Ty::Void, Repr::Int))
            })?;
        }
        _ => {}
    }
    Ok(())
}

/// `http.request` and `http.get`, and the `https` pair, in all three of
/// node's shapes: `(url[, options][, callback])` and `(options[, callback])`.
///
/// Which argument is which is read off the source, the way `listen`'s host
/// and callback are: an object written out is the options and a function is
/// the callback, and the checker's rule has already refused anything else.
/// The options are read where they are written, each becoming one call on
/// the request before `end` sends it, and a callback is a one-time
/// `response` listener, which is what node registers it as.
pub fn client_request<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let what = cx.name();
    let args: Vec<&'a Expression<'a>> =
        cx.call.arguments.iter().filter_map(|a| a.as_expression()).collect();
    let Some(&first) = args.first() else {
        return err(b.file, cx.span, format!("`{what}` needs a URL or its options"));
    };
    let is_options = |e: &Expression<'a>| matches!(e.without_parentheses(), Expression::ObjectExpression(_));
    let (url_e, options_e, callback_e) = if is_options(first) {
        (None, Some(first), args.get(1).copied())
    } else if args.get(1).is_some_and(|e| is_options(e)) {
        (Some(first), args.get(1).copied(), args.get(2).copied())
    } else {
        (Some(first), None, args.get(1).copied())
    };
    let secure = cx.member.surface == "https";

    // The URL as written, where one was.
    let mut url = match url_e {
        None => Operand::Const(Const::Undef),
        Some(input) => {
            let (rv, ty, repr) = b.expr(input)?;
            match ty.inner() {
                Ty::Url => {
                    let u = b.materialise(rv, ty, repr);
                    let rv = b.rt_call("ts_url_href", vec![u], Ty::Str, Repr::F64);
                    b.into_temp(rv, Ty::Str, Repr::F64)
                }
                _ => {
                    let (rv, ty, repr) = b.convert(rv, ty, repr, &Ty::Str, Repr::F64);
                    b.materialise(rv, ty, repr)
                }
            }
        }
    };

    let undef = || Operand::Const(Const::Undef);
    let nan = || Operand::Const(Const::F64(f64::NAN.to_bits()));
    let get = b.intern("GET");
    let mut method = Operand::Const(Const::Str(get));
    let mut headers = undef();
    let (mut protocol, mut host, mut path, mut auth, mut servername) =
        (undef(), undef(), undef(), undef(), undef());
    let (mut port, mut default_port) = (nan(), nan());
    let mut timeout = None;
    let mut signal = None;
    // `agent`: `None` is the module's global pool; otherwise the pool and
    // whether it is one, `false` being a connection of the request's own.
    let mut agent: Option<(Operand, Operand)> = None;
    let mut send_host = true;
    // The record layer's options, which make a context of the request's own.
    let (mut ca, mut cert, mut key) = (undef(), undef(), undef());
    let mut reject = Operand::Const(Const::Bool(true));
    let mut context = None;
    let mut has_tls_options = false;
    let mut targets = false;

    if let Some(Expression::ObjectExpression(o)) = options_e.map(|e| e.without_parentheses()) {
        for p in &o.properties {
            let ObjectPropertyKind::ObjectProperty(p) = p else {
                return err(b.file, cx.span, format!("`{what}`'s options are named, not spread"));
            };
            let Some(name) = p.key.static_name() else {
                return err(b.file, cx.span, format!("a `{what}` option's name has to be written out"));
            };
            let str_of = |b: &mut Builder<'a>| -> R<Operand> {
                let (rv, t, r) = b.expr_as(&p.value, &Ty::Str, Repr::F64)?;
                Ok(b.materialise(rv, t, r))
            };
            let num_of = |b: &mut Builder<'a>| -> R<Operand> {
                let (rv, t, r) = b.expr_as(&p.value, &Ty::Num, Repr::F64)?;
                Ok(b.materialise(rv, t, r))
            };
            match name.as_ref() {
                "method" => method = str_of(b)?,
                "headers" => headers = read_headers(b, cx.span, &p.value, what)?,
                "protocol" => { protocol = str_of(b)?; targets = true; }
                // `hostname` wins over `host`, which is node's own precedence.
                "hostname" => { host = str_of(b)?; targets = true; }
                "host" => {
                    if matches!(host, Operand::Const(Const::Undef)) { host = str_of(b)?; }
                    targets = true;
                }
                "port" => { port = num_of(b)?; targets = true; }
                "defaultPort" => { default_port = num_of(b)?; targets = true; }
                "path" => { path = str_of(b)?; targets = true; }
                "auth" => auth = str_of(b)?,
                "timeout" => timeout = Some(num_of(b)?),
                "signal" => {
                    let (rv, t, r) = b.expr(&p.value)?;
                    signal = Some(b.materialise(rv, t, r));
                }
                "agent" => {
                    let ty = b.node_ty(p.value.node_id());
                    agent = Some(match ty.inner() {
                        Ty::Agent => {
                            let (rv, t, r) = b.expr(&p.value)?;
                            (b.materialise(rv, t, r), Operand::Const(Const::Bool(true)))
                        }
                        // `Agent | false`, which is how node types the
                        // option: the tag says which, and the pointer is
                        // read either way, being bits under a tag that the
                        // runtime is told to ignore where it is the boolean.
                        Ty::Sum(_) => {
                            let Some((slot, tag)) = b.a.slot_of(ty.inner(), &Ty::Agent) else {
                                return err(b.file, cx.span, format!("`agent` is `false` or an `Agent`, and this is a `{ty}`"));
                            };
                            let (rv, t, r) = b.expr(&p.value)?;
                            let word = b.materialise(rv, t, r);
                            let got = b.into_temp(RValue::SumTag(word.clone()), Ty::Num, Repr::Int);
                            let is_agent = b.into_temp(
                                RValue::Binary(BinOp::Eq, got, Operand::Const(Const::Int(i64::from(tag)))),
                                Ty::Bool,
                                Repr::Int,
                            );
                            let ptr = b.into_temp(RValue::SumGet { value: word, ty: Ty::Agent, slot }, Ty::Agent, Repr::F64);
                            (ptr, is_agent)
                        }
                        _ => {
                            if !matches!(p.value.without_parentheses(), Expression::BooleanLiteral(l) if !l.value) {
                                return err(b.file, cx.span, "`agent` is `false` written out, or an `Agent`: node throws for any other value");
                            }
                            (undef(), Operand::Const(Const::Bool(false)))
                        }
                    });
                }
                "setHost" => {
                    let (rv, t, r) = b.expr_as(&p.value, &Ty::Bool, Repr::Int)?;
                    let v = b.materialise(rv, t, r);
                    send_host = !matches!(v, Operand::Const(Const::Bool(false)));
                    if !matches!(v, Operand::Const(Const::Bool(_))) {
                        return err(b.file, cx.span, "`setHost` is `true` or `false`, written out");
                    }
                }
                "ca" => { ca = str_of(b)?; has_tls_options = true; }
                "cert" => { cert = str_of(b)?; has_tls_options = true; }
                "key" => { key = str_of(b)?; has_tls_options = true; }
                "rejectUnauthorized" => {
                    let (rv, t, r) = b.expr_as(&p.value, &Ty::Bool, Repr::Int)?;
                    reject = b.materialise(rv, t, r);
                    has_tls_options = true;
                }
                "servername" => servername = str_of(b)?,
                "secureContext" => {
                    let (rv, t, r) = b.expr(&p.value)?;
                    context = Some(b.materialise(rv, t, r));
                }
                other => {
                    return err(b.file, cx.span, format!("`{what}` does not read a `{other}` option"));
                }
            }
        }
    }

    // Node's `(options)` shape has no URL, and `(url, options)` lets a part
    // written out override the URL's own; both are one assembly in the
    // runtime, which is also where a protocol the module does not speak is
    // thrown for.
    if url_e.is_none() || targets {
        let rv = b.rt_call(
            "ts_http_url_from",
            vec![url, protocol, host, port, path, default_port, Operand::Const(Const::Bool(secure))],
            Ty::Str,
            Repr::F64,
        );
        url = b.into_temp(rv, Ty::Str, Repr::F64);
    }

    // The scheme is the module's rather than the URL's, which is what makes
    // `http.request` unable to link the record layer at all: `node:https` is a
    // different import and a different helper.
    let helper = if secure { "ts_https_request" } else { "ts_http_request" };
    let rv = b.rt_call(helper, vec![url, method, headers], Ty::ClientRequest, Repr::F64);
    let req = b.into_temp(rv, Ty::ClientRequest, Repr::F64);
    let apply = |b: &mut Builder<'a>, helper: &'static str, mut extra: Vec<Operand>| {
        let mut argv = vec![req.clone()];
        argv.append(&mut extra);
        let call = b.rt_call(helper, argv, Ty::Void, Repr::Int);
        b.emit(StmtKind::Eval(call));
    };
    if let Some(ms) = timeout { apply(b, "ts_creq_set_timeout", vec![ms]); }
    if let Some(sg) = signal { apply(b, "ts_creq_set_signal", vec![sg]); }
    if let Some((pool, is_agent)) = agent { apply(b, "ts_creq_set_agent", vec![pool, is_agent]); }
    if !send_host { apply(b, "ts_creq_set_host", vec![Operand::Const(Const::Bool(false))]); }
    if !matches!(auth, Operand::Const(Const::Undef)) { apply(b, "ts_creq_set_auth", vec![auth]); }
    if secure && (has_tls_options || context.is_some() || !matches!(servername, Operand::Const(Const::Undef))) {
        let ctx = match context {
            Some(ctx) => ctx,
            None if has_tls_options => {
                let alpn = b.intern("http/1.1");
                let rv = b.rt_call(
                    "ts_tlsctx_new",
                    vec![cert, key, ca, Operand::Const(Const::Str(alpn)), reject, Operand::Const(Const::Bool(false))],
                    Ty::SecureContext,
                    Repr::F64,
                );
                b.into_temp(rv, Ty::SecureContext, Repr::F64)
            }
            None => undef(),
        };
        apply(b, "ts_creq_set_tls", vec![ctx, servername]);
    }

    // The callback, which node registers as a one-time `response` listener:
    // typed against the row's signature so the runtime calls it as one.
    if let Some(cbe) = callback_e {
        let Some(ev) = crate::api::event::find("http.ClientRequest.prototype", "response", false) else {
            return err(b.file, cx.span, "`http.ClientRequest` has no `response` event");
        };
        let want = crate::api::event::listener_ty_built(b.a, ev, &Ty::ClientRequest);
        let (crv, ct, cr) = b.expr_as(cbe, &want, Repr::F64)?;
        let cb = b.materialise(crv, ct, cr);
        let call = b.rt_call(
            ev.set,
            vec![
                req.clone(),
                cb,
                Operand::Const(Const::F64(1f64.to_bits())),
                Operand::Const(Const::ElemOps(Ty::Num)),
            ],
            Ty::Void,
            Repr::Int,
        );
        b.emit(StmtKind::Eval(call));
    }
    // `get` is `request` with the body ended, which is node's own difference.
    if what == "get" {
        let call = b.rt_call("ts_creq_end", vec![req.clone()], Ty::Void, Repr::Int);
        b.emit(StmtKind::Eval(call));
    }
    Ok((RValue::Use(req), Ty::ClientRequest, Repr::F64))
}

/// The head a request carries, through the `Headers` it already holds. One
/// object rather than a second header store, so `req.headers.get(...)` and
/// `req.getHeader(...)` answer about the same rows.
fn creq_head<'a>(b: &mut Builder<'a>, cx: &Cx<'a>) -> R<Operand> {
    let recv = cx.receiver(b)?;
    let rv = b.rt_call("ts_creq_headers", vec![recv], Ty::Headers, Repr::F64);
    Ok(b.into_temp(rv, Ty::Headers, Repr::F64))
}

pub fn creq_set_header<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let hs = creq_head(b, &cx)?;
    let (name, value) = two_strings(b, &cx, "setHeader")?;
    let call = b.rt_call("ts_headers_set", vec![hs, name, value], Ty::Void, Repr::Int);
    b.emit(StmtKind::Eval(call));
    Ok((RValue::Use(Operand::Const(Const::Undef)), Ty::Void, Repr::Int))
}

pub fn creq_get_header<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let hs = creq_head(b, &cx)?;
    let name = one_string(b, &cx, "getHeader")?;
    let out = Ty::Str.opt_with(crate::ty::Nullish::NULL);
    let rv = b.rt_call("ts_headers_get", vec![hs, name], out.clone(), Repr::F64);
    Ok((rv, out, Repr::F64))
}

pub fn creq_has_header<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let hs = creq_head(b, &cx)?;
    let name = one_string(b, &cx, "hasHeader")?;
    let rv = b.rt_call("ts_headers_has", vec![hs, name], Ty::Bool, Repr::Int);
    Ok((rv, Ty::Bool, Repr::Int))
}

/// `req.setTimeout(ms[, callback])`: the callback is a `timeout` listener,
/// which is what node registers it as.
pub fn creq_set_timeout<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let recv = cx.receiver(b)?;
    let Some(e) = cx.call.arguments.first().and_then(|a| a.as_expression()) else {
        return err(b.file, cx.span, "`setTimeout` needs a time in milliseconds");
    };
    let (rv, t, r) = b.expr_as(e, &Ty::Num, Repr::F64)?;
    let ms = b.materialise(rv, t, r);
    if let Some(cbe) = cx.call.arguments.get(1).and_then(|a| a.as_expression()) {
        let Some(ev) = crate::api::event::find("http.ClientRequest.prototype", "timeout", false) else {
            return err(b.file, cx.span, "`http.ClientRequest` has no `timeout` event");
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
    let call = b.rt_call("ts_creq_set_timeout", vec![recv.clone(), ms], Ty::Void, Repr::Int);
    b.emit(StmtKind::Eval(call));
    Ok((RValue::Use(recv), cx.recv_ty.clone(), cx.repr))
}

pub fn creq_remove_header<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let hs = creq_head(b, &cx)?;
    let name = one_string(b, &cx, "removeHeader")?;
    let call = b.rt_call("ts_headers_delete", vec![hs, name], Ty::Void, Repr::Int);
    b.emit(StmtKind::Eval(call));
    Ok((RValue::Use(Operand::Const(Const::Undef)), Ty::Void, Repr::Int))
}

pub fn creq_write<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let recv = cx.receiver(b)?;
    let Some(e) = cx.call.arguments.first().and_then(|a| a.as_expression()) else {
        return err(b.file, cx.span, "`write` needs something to write");
    };
    creq_chunk(b, e, recv, "ts_creq_write", "ts_creq_write_bytes")?;
    Ok((RValue::Use(Operand::Const(Const::Undef)), Ty::Void, Repr::Int))
}

pub fn creq_end<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let recv = cx.receiver(b)?;
    match cx.call.arguments.first().and_then(|a| a.as_expression()) {
        Some(e) => creq_chunk(b, e, recv, "ts_creq_end_str", "ts_creq_end_bytes")?,
        None => {
            let call = b.rt_call("ts_creq_end", vec![recv], Ty::Void, Repr::Int);
            b.emit(StmtKind::Eval(call));
        }
    }
    Ok((RValue::Use(Operand::Const(Const::Undef)), Ty::Void, Repr::Int))
}

/// A chunk that is a string or bytes, which is one member rather than two for
/// the reason a response's `write` is: node's is one and the type decides.
fn creq_chunk<'a>(
    b: &mut Builder<'a>,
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
    b.emit(StmtKind::Eval(call));
    Ok(())
}

fn one_string<'a>(b: &mut Builder<'a>, cx: &Cx<'a>, what: &str) -> R<Operand> {
    let Some(e) = cx.call.arguments.first().and_then(|a| a.as_expression()) else {
        return err(b.file, cx.span, format!("`{what}` needs a name"));
    };
    let (rv, t, r) = b.expr_as(e, &Ty::Str, Repr::F64)?;
    Ok(b.materialise(rv, t, r))
}

fn two_strings<'a>(b: &mut Builder<'a>, cx: &Cx<'a>, what: &str) -> R<(Operand, Operand)> {
    let name = one_string(b, cx, what)?;
    let Some(e) = cx.call.arguments.get(1).and_then(|a| a.as_expression()) else {
        return err(b.file, cx.span, format!("`{what}` needs a value"));
    };
    let (rv, t, r) = b.expr_as(e, &Ty::Str, Repr::F64)?;
    Ok((name, b.materialise(rv, t, r)))
}

/// `new http.Agent(options?)`, the options read where they are written and
/// handed over as one call each; the checker has refused a name this does
/// not take.
pub fn agent_new<'a>(b: &mut Builder<'a>, n: &'a NewExpression<'a>) -> R<(RValue, Ty, Repr)> {
    let rv = b.rt_call("ts_agent_new", vec![], Ty::Agent, Repr::F64);
    let agent = b.into_temp(rv, Ty::Agent, Repr::F64);
    if let Some(Expression::ObjectExpression(o)) = n.arguments.first().and_then(|a| a.as_expression()).map(|e| e.without_parentheses()) {
        for p in &o.properties {
            let ObjectPropertyKind::ObjectProperty(p) = p else {
                return err(b.file, n.span, "`new Agent`'s options are named, not spread");
            };
            let Some(name) = p.key.static_name() else {
                return err(b.file, n.span, "an option's name has to be written out");
            };
            let (helper, want, repr) = match name.as_ref() {
                "keepAlive" => ("ts_agent_set_keep_alive", Ty::Bool, Repr::Int),
                "keepAliveMsecs" => ("ts_agent_set_keep_alive_msecs", Ty::Num, Repr::F64),
                "maxSockets" => ("ts_agent_set_max_sockets", Ty::Num, Repr::F64),
                "maxFreeSockets" => ("ts_agent_set_max_free", Ty::Num, Repr::F64),
                "maxTotalSockets" => ("ts_agent_set_max_total", Ty::Num, Repr::F64),
                "timeout" => ("ts_agent_set_timeout", Ty::Num, Repr::F64),
                "scheduling" => ("ts_agent_set_scheduling", Ty::Str, Repr::F64),
                other => return err(b.file, n.span, format!("`new Agent` does not read a `{other}` option")),
            };
            let (rv, t, r) = b.expr_as(&p.value, &want, repr)?;
            let v = b.materialise(rv, t, r);
            let call = b.rt_call(helper, vec![agent.clone(), v], Ty::Void, Repr::Int);
            b.emit(StmtKind::Eval(call));
        }
    }
    Ok((RValue::Use(agent), Ty::Agent, Repr::F64))
}

/// `formData()` on either message: the entry union's counting pair and the
/// two tags cross with the call, the runtime never naming a shape.
pub fn form_data<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let recv = cx.receiver(b)?;
    // The member's own answer rather than the call's: a call through a key,
    // `raw[key]()`, answers every member's union.
    let out = cx.ty.clone();
    let Ty::Promise(inner) = out.inner() else {
        return err(b.file, cx.span, "`formData` answers a promise of a FormData");
    };
    let Ty::FormData(value) = inner.inner() else {
        return err(b.file, cx.span, "`formData` answers a FormData");
    };
    let Some((_, string_tag)) = b.a.slot_of(&Ty::Sum(*value), &Ty::Str) else {
        return err(b.file, cx.span, "FormData string tag is missing");
    };
    let Some((_, file_tag)) = b.a.slot_of(&Ty::Sum(*value), &Ty::File) else {
        return err(b.file, cx.span, "FormData File tag is missing");
    };
    let args = vec![
        recv,
        Operand::Const(Const::ElemOps(Ty::Sum(*value))),
        Operand::Const(Const::Int(i64::from(string_tag))),
        Operand::Const(Const::Int(i64::from(file_tag))),
    ];
    let rv = b.rt_call("ts_msg_form_data", args, out.clone(), Repr::F64);
    Ok((rv, out, Repr::F64))
}
