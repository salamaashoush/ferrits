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
    let Init { method, headers, body_str, body_bytes, follow } =
        read_init(b, &cx, init, "fetch")?;

    let out = Ty::Promise(Box::new(Ty::Response));
    let rv = b.rt_call(
        "ts_fetch",
        vec![url, method, headers, body_str, body_bytes, follow],
        out.clone(),
        Repr::F64,
    );
    Ok((rv, out, Repr::F64))
}

/// What an init came to, each already a value the helper takes.
struct Init {
    method: Operand,
    headers: Operand,
    body_str: Operand,
    body_bytes: Operand,
    follow: Operand,
}

fn read_init<'a>(
    b: &mut Builder<'a>,
    cx: &Cx<'a>,
    init: Option<&'a Expression<'a>>,
    what: &str,
) -> R<Init> {
    let get = b.intern("GET");
    let mut out = Init {
        method: Operand::Const(Const::Str(get)),
        headers: Operand::Const(Const::Undef),
        body_str: Operand::Const(Const::Undef),
        body_bytes: Operand::Const(Const::Undef),
        follow: Operand::Const(Const::Bool(true)),
    };
    let Some(e) = init else { return Ok(out) };
    let Expression::ObjectExpression(o) = e.without_parentheses() else {
        return err(
            b.file,
            cx.span,
            format!(
                "`{what}` takes its options written out at the call, as \
                 `{{ method, headers, body }}`"
            ),
        );
    };
    for p in &o.properties {
        let ObjectPropertyKind::ObjectProperty(p) = p else {
            return err(b.file, cx.span, format!("`{what}`'s options are named, not spread"));
        };
        let Some(name) = p.key.static_name() else {
            return err(b.file, cx.span, format!("a `{what}` option's name has to be written out"));
        };
        match name.as_ref() {
            "method" => {
                let (rv, t, r) = b.expr_as(&p.value, &Ty::Str, Repr::F64)?;
                out.method = b.materialise(rv, t, r);
            }
            "headers" => out.headers = read_headers(b, cx, &p.value, what)?,
            "body" => {
                let (rv, t, r) = b.expr(&p.value)?;
                match t.inner() {
                    Ty::TypedArray(_) => {
                        out.body_bytes = b.materialise(rv, t, r);
                    }
                    _ => {
                        let (rv, t, r) = b.convert(rv, t, r, &Ty::Str, Repr::F64);
                        out.body_str = b.materialise(rv, t, r);
                    }
                }
            }
            // Node's third value, `manual`, hands the redirect back as the
            // response it was; `error` rejects. Only the first two are here,
            // and the third is refused by name rather than answered as one of
            // them.
            "redirect" => {
                let Some(word) = literal_word(&p.value) else {
                    return err(
                        b.file,
                        cx.span,
                        "`redirect` is one of `follow` and `manual`, written out",
                    );
                };
                match word.as_str() {
                    "follow" => out.follow = Operand::Const(Const::Bool(true)),
                    "manual" => out.follow = Operand::Const(Const::Bool(false)),
                    other => {
                        return err(
                            b.file,
                            cx.span,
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
                    cx.span,
                    format!(
                        "`{what}` here reads `method`, `headers`, `body` and \
                         `redirect`, and this object has a `{other}`"
                    ),
                )
            }
        }
    }
    Ok(out)
}

/// The header set: either a `Headers` the program already has, or an object
/// written out at the call, which becomes one `append` per name.
///
/// `append` rather than `set`, because it is what makes a repeated name one
/// row joined by a comma; an object literal cannot repeat a key, but a
/// `Headers` handed in may already hold one.
fn read_headers<'a>(
    b: &mut Builder<'a>,
    cx: &Cx<'a>,
    e: &'a Expression<'a>,
    what: &str,
) -> R<Operand> {
    if let Expression::ObjectExpression(o) = e.without_parentheses() {
        let rv = b.rt_call("ts_headers_new", vec![], Ty::Headers, Repr::F64);
        let hs = b.into_temp(rv, Ty::Headers, Repr::F64);
        for p in &o.properties {
            let ObjectPropertyKind::ObjectProperty(p) = p else {
                return err(b.file, cx.span, format!("`{what}`'s headers are named, not spread"));
            };
            let Some(name) = p.key.static_name() else {
                return err(b.file, cx.span, "a header's name has to be written out");
            };
            let key = Operand::Const(Const::Str(b.intern(&name)));
            let (rv, t, r) = b.expr_as(&p.value, &Ty::Str, Repr::F64)?;
            let v = b.materialise(rv, t, r);
            let call =
                b.rt_call("ts_headers_append", vec![hs.clone(), key, v], Ty::Void, Repr::Int);
            b.emit(StmtKind::Eval(call));
        }
        return Ok(hs);
    }
    let (rv, t, r) = b.expr(e)?;
    if t.inner() != &Ty::Headers {
        return err(
            b.file,
            cx.span,
            format!("`{what}`'s headers are a `Headers` or an object written out at the call, and this is a `{t}`"),
        );
    }
    Ok(b.materialise(rv, t, r))
}

/// A string literal, for the options whose value is one of a named set.
fn literal_word(e: &Expression<'_>) -> Option<String> {
    match e.without_parentheses() {
        Expression::StringLiteral(s) => Some(s.value.to_string()),
        _ => None,
    }
}
