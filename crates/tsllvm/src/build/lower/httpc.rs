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
    // A `Request` the program built rather than an init written at the call.
    // Everything the request carries is read off it, which is why this is one
    // helper rather than a second client.
    if ty.inner() == &Ty::Request {
        let req = b.materialise(rv, ty, repr);
        let init = cx.call.arguments.get(1).and_then(|a| a.as_expression());
        let init = read_init(b, cx.span, init, "fetch")?;
        if init.describes_message {
            return err(
                b.file,
                cx.span,
                "a `Request` already carries its method, headers and body: an \
                 init beside one may only name `redirect` and `signal`",
            );
        }
        let out = Ty::Promise(Box::new(Ty::Response));
        let rv = b.rt_call(
            "ts_fetch_request",
            vec![req, init.follow, init.signal],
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

    let init = cx.call.arguments.get(1).and_then(|a| a.as_expression());
    let init = read_init(b, cx.span, init, "fetch")?;

    let out = Ty::Promise(Box::new(Ty::Response));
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
        follow: Operand::Const(Const::Bool(true)),
        signal: Operand::Const(Const::Undef),
        form: false,
        describes_message: false,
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
            // Node's third value, `manual`, hands the redirect back as the
            // response it was; `error` rejects. Only the first two are here,
            // and the third is refused by name rather than answered as one of
            // them.
            "redirect" => {
                let Some(word) = literal_word(&p.value) else {
                    return err(
                        b.file,
                        span,
                        "`redirect` is one of `follow` and `manual`, written out",
                    );
                };
                match word.as_str() {
                    "follow" => out.follow = Operand::Const(Const::Bool(true)),
                    "manual" => out.follow = Operand::Const(Const::Bool(false)),
                    other => {
                        return err(
                            b.file,
                            span,
                            format!(
                                "`redirect` here is `follow` or `manual`, and this is \
                                 `{other}`: `error` would need a rejection this does not \
                                 tell apart from a failure"
                            ),
                        )
                    }
                }
            }
            other => {
                return err(
                    b.file,
                    span,
                    format!(
                        "`{what}` here reads `method`, `headers`, `body`, \
                         `redirect`, `duplex` and `signal`, and this object has \
                         a `{other}`"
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
    if cx.call.arguments.is_empty() {
        return err(b.file, cx.span, "`Response.json` needs a value");
    }
    let (rv, _, _) = b.json_stringify(cx.call, cx.span)?;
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
    let init = n.arguments.get(1).and_then(|a| a.as_expression());
    let init = read_init(b, n.span, init, "new Request")?;
    if init.duplex || !matches!(init.signal, Operand::Const(Const::Undef)) {
        return err(
            b.file,
            n.span,
            "`duplex` and `signal` describe a request being made rather than one \
             being built; write them on the `fetch` that sends this",
        );
    }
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
    Ok((rv, Ty::Request, Repr::F64))
}

/// `http.request(url, options?)`, `http.get`, and the `https` pair.
///
/// The options are read where they are written, exactly as `fetch`'s init is,
/// so `method` and `headers` are checked at compile time and a name this does
/// not implement is an error naming it. `get` is `request` with the body ended
/// for you, which is the whole of node's difference between them.
pub fn client_request<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let Some(input) = cx.call.arguments.first().and_then(|a| a.as_expression()) else {
        return err(b.file, cx.span, "`request` needs a URL");
    };
    let (rv, ty, repr) = b.expr(input)?;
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
    let init = cx.call.arguments.get(1).and_then(|a| a.as_expression());
    let init = read_init(b, cx.span, init, cx.name())?;
    if init.stream_body
        || !matches!(init.body_str, Operand::Const(Const::Undef))
        || !matches!(init.body_bytes, Operand::Const(Const::Undef))
    {
        return err(
            b.file,
            cx.span,
            "a request's body is written into it rather than given to it: call \
             `req.write(...)` or `req.end(body)`",
        );
    }
    if init.duplex || !matches!(init.signal, Operand::Const(Const::Undef)) {
        return err(
            b.file,
            cx.span,
            "`duplex` and `signal` are `fetch`'s: a request destroys with \
             `req.destroy()`",
        );
    }
    // The scheme is the module's rather than the URL's, which is what makes
    // `http.request` unable to link the record layer at all: `node:https` is a
    // different import and a different helper.
    let helper = if cx.member.surface == "https" { "ts_https_request" } else { "ts_http_request" };
    let rv = b.rt_call(
        helper,
        vec![url, init.method, init.headers],
        Ty::ClientRequest,
        Repr::F64,
    );
    let req = b.into_temp(rv, Ty::ClientRequest, Repr::F64);
    // `get` is `request` with the body ended, which is node's own difference.
    if cx.name() == "get" {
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
