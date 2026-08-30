//! Pass A over a call: what `f(x)`, `new C(x)` and a builtin's static answer,
//! and the shape an options argument has to have.

use super::*;
use super::decl::{CONFLICTING_JSON, Flat, RECURSIVE_JSON, UNDEFINED_JSON};

impl<'a> Infer<'a> {
    /// `JSON.stringify(value, replacer, space)`, checked at the call.
    ///
    /// The value's type is what decides whether this can be written at all, so
    /// the check is a walk over it rather than an assignability test. A
    /// replacer is a function or a list of names, and neither is built: what
    /// goes there is `null`, which is what a program writes anyway to reach
    /// the third argument.
    fn json_stringify(&mut self, c: &'a CallExpression<'a>, span: Span) -> Ty {
        let Some(e) = c.arguments.first().and_then(|a| a.as_expression()) else {
            self.err(span, "`JSON.stringify` needs a value");
            return Ty::Str;
        };
        let got = self.tc_expr(e, None);
        let mut seen = Vec::new();
        if let Some(why) = self.json_unwritable(&got, &mut seen) {
            self.err(e.span(), why);
        }
        if let Some(r) = c.arguments.get(1).and_then(|a| a.as_expression()) {
            if !matches!(r, Expression::NullLiteral(_)) {
                self.err(
                    r.span(),
                    "a `JSON.stringify` replacer is not built yet; `null` is what goes here",
                );
            }
        }
        if let Some(sp) = c.arguments.get(2).and_then(|a| a.as_expression()) {
            let t = self.tc_expr(sp, None);
            if !matches!(t.inner(), Ty::Num | Ty::Str | Ty::StrLit(_)) {
                self.err(
                    sp.span(),
                    format!("`JSON.stringify`'s spacing is a number or a string; this is a {t}"),
                );
            }
        }
        if c.arguments.len() > 3 {
            self.err(span, "`JSON.stringify` takes a value, a replacer and a spacing");
        }
        Ty::Str
    }

    /// Why this type cannot be written as JSON, or `None`.
    ///
    /// Everything the standard defines and nobody means is refused by name: a
    /// `Map` and a `Set` are `{}` there, a function and `undefined` disappear,
    /// and a promise is its own empty object. Answering those quietly is the
    /// kind of divergence that is discovered in production.
    fn json_unwritable(&self, t: &Ty, seen: &mut Vec<u32>) -> Option<String> {
        match t.inner() {
            Ty::Num | Ty::Bool | Ty::Str | Ty::StrLit(_) | Ty::StrSet(_) | Ty::Null
            | Ty::TypedArray(_) => None,
            Ty::Array(e) => self.json_unwritable(e, seen),
            Ty::Tuple(es) => es.iter().find_map(|e| self.json_unwritable(e, seen)),
            Ty::Shape(i) => {
                if seen.contains(i) {
                    return Some(RECURSIVE_JSON.into());
                }
                let sh = self.a.shapes.get(*i as usize)?;
                // Key order is observable and a layout is shared between every
                // spelling of the same fields, so one written two ways has no
                // single order to write it in.
                if sh.key_conflict {
                    return Some(CONFLICTING_JSON.into());
                }
                let fields = sh.fields.clone();
                seen.push(*i);
                let bad = fields.iter().find_map(|f| self.json_unwritable(&f.ty, seen));
                seen.pop();
                bad
            }
            // A class declares its properties once and in one order, and a
            // base's come first because that is the order the constructors
            // assign them in. A `#private` field is not a property.
            Ty::Class(c) => {
                let ci = self.a.classes.get(c)?;
                let fields = ci.fields.clone();
                fields
                    .iter()
                    .filter(|f| !f.name.starts_with('#'))
                    .find_map(|f| self.json_unwritable(&f.ty, seen))
            }
            Ty::Undef => Some(UNDEFINED_JSON.into()),
            other => Some(format!(
                "`JSON.stringify` of a {other} is not written yet; the standard makes it `{{}}` or drops it, which is never what a program meant"
            )),
        }
    }

    /// A literal of callbacks at a call site, checked against the names the
    /// standard gives it.
    ///
    /// The object has to be written out here rather than passed in, which is
    /// what lets the names be read now: a field this does not have is an error
    /// naming it, where a runtime lookup would have been a default nobody
    /// asked for. It is one function because a source, a sink and a
    /// transformer are the same shape with different names in them.
    ///
    /// Each callback answers nothing rather than `Awaitable<Void>`, which is
    /// the type `serve`'s handler uses and which works there because both its
    /// arms answer a pointer. `void` and `Promise<void>` do not agree about
    /// even that, so a callback written one way and called the other reads a
    /// return register nobody wrote; an `async` one is refused below rather
    /// than called and hoped about.
    fn callback_literal(
        &mut self,
        e: &'a Expression<'a>,
        what: &str,
        example: &str,
        fields: &[(&str, Ty)],
        unbuilt: &[(&str, &str)],
    ) {
        let Expression::ObjectExpression(o) = e else {
            self.err(
                e.span(),
                format!("the {what} has to be written out at the call here, as `{example}`"),
            );
            return;
        };
        for p in &o.properties {
            let ObjectPropertyKind::ObjectProperty(p) = p else {
                self.err(e.span(), format!("spreading into a {what} is not supported"));
                continue;
            };
            let Some(name) = p.key.static_name() else {
                self.err(e.span(), format!("a computed key in a {what} is not supported"));
                continue;
            };
            if let Some((_, why)) = unbuilt.iter().find(|(k, _)| *k == name.as_ref()) {
                self.err(p.value.span(), (*why).to_string());
                continue;
            }
            let Some((_, want)) = fields.iter().find(|(k, _)| *k == name.as_ref()) else {
                self.err(
                    p.value.span(),
                    format!("`{name}` is not a field of a {what}"),
                );
                continue;
            };
            let is_async = match &p.value {
                Expression::ArrowFunctionExpression(a) => a.r#async,
                Expression::FunctionExpression(f) => f.r#async,
                _ => false,
            };
            if is_async {
                self.err(
                    p.value.span(),
                    format!("an `async {name}` is not built yet: a callback that may or may not answer a promise has no one calling convention, so this one answers nothing"),
                );
                continue;
            }
            let got = self.tc_expr(&p.value, Some(want));
            self.check(p.value.span(), &got, want);
        }
    }

    /// A function of no arguments answering nothing, which is what `cancel`,
    /// `close` and `abort` all are here.
    fn takes_nothing(&self) -> Ty {
        Ty::Fn(Box::new(crate::ty::FnTy { params: Vec::new(), ret: Ty::Void }))
    }

    fn takes(&self, params: Vec<Ty>) -> Ty {
        Ty::Fn(Box::new(crate::ty::FnTy { params, ret: Ty::Void }))
    }

    /// What a stream carries, off the type argument where one is written.
    ///
    /// Bytes by default, because that is what a body is. A chunk has to be a
    /// counted pointer, since it travels through a promise and the promise is
    /// given the pair that releases it, so a stream of numbers is refused by
    /// name rather than answered wrongly.
    fn chunk_arg(&mut self, n: &'a NewExpression<'a>, at: usize, what: &str) -> Ty {
        let Some(a) = &n.type_arguments else {
            return Ty::TypedArray(crate::ty::Prim::U8);
        };
        let Some(p) = a.params.get(at) else {
            return Ty::TypedArray(crate::ty::Prim::U8);
        };
        let t = self.resolve(p);
        match t {
            Ty::Str | Ty::TypedArray(_) => t,
            other => {
                self.err(
                    n.span,
                    format!("a `{what}` carries `Uint8Array` or `string` chunks here; this one says {other}"),
                );
                Ty::TypedArray(crate::ty::Prim::U8)
            }
        }
    }

    /// The underlying source of `new ReadableStream`, checked at the call.
    ///
    /// Three functions, each with the signature the standard gives it, and
    /// nothing else: `type: "bytes"` is the BYOB reader, which waits on the
    /// aliasing decision, and it says so by name rather than being taken and
    /// ignored.
    fn stream_source(&mut self, e: &'a Expression<'a>, ctl: &Ty) {
        let takes_ctl = self.takes(vec![ctl.clone()]);
        let none = self.takes_nothing();
        self.callback_literal(
            e,
            "`ReadableStream` source",
            "{ pull(c) { ... } }",
            &[
                ("start", takes_ctl.clone()),
                ("pull", takes_ctl),
                ("cancel", none),
            ],
            &[(
                "type",
                "`type: \"bytes\"` is the BYOB reader, which is not built yet",
            )],
        );
    }

    /// The underlying sink of `new WritableStream`. `write` is handed the chunk
    /// and the controller, which is the writable under a second type.
    fn stream_sink(&mut self, e: &'a Expression<'a>, chunk: &Ty, ctl: &Ty) {
        let takes_ctl = self.takes(vec![ctl.clone()]);
        let takes_chunk = self.takes(vec![chunk.clone(), ctl.clone()]);
        let none = self.takes_nothing();
        self.callback_literal(
            e,
            "`WritableStream` sink",
            "{ write(chunk) { ... } }",
            &[
                ("start", takes_ctl),
                ("write", takes_chunk),
                ("close", none.clone()),
                ("abort", none),
            ],
            &[(
                "type",
                "a `WritableStream` has no `type`; the standard reserves the field and defines no value for it",
            )],
        );
    }

    /// The transformer of `new TransformStream`. `transform` is handed a chunk
    /// and the controller it enqueues the result through.
    fn stream_transformer(&mut self, e: &'a Expression<'a>, chunk: &Ty, ctl: &Ty) {
        let takes_ctl = self.takes(vec![ctl.clone()]);
        let takes_chunk = self.takes(vec![chunk.clone(), ctl.clone()]);
        self.callback_literal(
            e,
            "transformer",
            "{ transform(chunk, c) { ... } }",
            &[
                ("start", takes_ctl.clone()),
                ("transform", takes_chunk),
                ("flush", takes_ctl),
            ],
            &[
                (
                    "readableType",
                    "`readableType` is reserved by the standard and defines no value",
                ),
                (
                    "writableType",
                    "`writableType` is reserved by the standard and defines no value",
                ),
                (
                    "cancel",
                    "a transformer's `cancel` is not built yet; the readable half's own is what a consumer reaches",
                ),
            ],
        );
    }

    /// `{ highWaterMark }`, which is the half of a queuing strategy that means
    /// anything here. A `size` function would let a program count a chunk as
    /// something other than one, and nothing reads that yet, so it is refused
    /// by name rather than accepted and ignored.
    fn queuing_strategy(&mut self, e: &'a Expression<'a>) {
        let Expression::ObjectExpression(o) = e else {
            self.err(
                e.span(),
                "the strategy has to be written out at the call here, as `{ highWaterMark: 4 }`",
            );
            return;
        };
        for p in &o.properties {
            let ObjectPropertyKind::ObjectProperty(p) = p else {
                self.err(e.span(), "spreading into a strategy is not supported");
                continue;
            };
            let Some(name) = p.key.static_name() else {
                self.err(e.span(), "a computed key in a strategy is not supported");
                continue;
            };
            match name.as_ref() {
                "highWaterMark" => {
                    let got = self.tc_expr(&p.value, Some(&Ty::Num));
                    self.check(p.value.span(), &got, &Ty::Num);
                }
                "size" => self.err(
                    p.value.span(),
                    "a `size` of a strategy is not built yet: a chunk counts as one, which is the default strategy the standard gives",
                ),
                other => self.err(
                    p.value.span(),
                    format!("`{other}` is not a field of a queuing strategy"),
                ),
            }
        }
    }

    /// `new Response(body, { status, headers })`, checked at the call.
    ///
    /// The object has to be written out here rather than passed in, which is
    /// what lets the names be read now: an option this does not have is an
    /// error naming it, where a runtime read would have been a default nobody
    /// asked for. What the values are is ordinary type checking.
    fn response_init(&mut self, e: &'a Expression<'a>) {
        let Expression::ObjectExpression(o) = e else {
            self.err(
                e.span(),
                "the init has to be written out at the call here, as `{ status: 404 }`",
            );
            return;
        };
        for p in &o.properties {
            let ObjectPropertyKind::ObjectProperty(p) = p else {
                self.err(e.span(), "spreading into a `Response` init is not supported");
                continue;
            };
            let Some(name) = p.key.static_name() else {
                self.err(e.span(), "a computed key in a `Response` init is not supported");
                continue;
            };
            match name.as_ref() {
                "status" => {
                    let got = self.tc_expr(&p.value, Some(&Ty::Num));
                    self.check(p.value.span(), &got, &Ty::Num);
                }
                "headers" => self.response_init_headers(&p.value),
                "statusText" => self.err(
                    p.value.span(),
                    "`statusText` is not built yet; the status line's words come from the code",
                ),
                other => self.err(
                    p.value.span(),
                    format!("`{other}` is not an option of a `Response` init"),
                ),
            }
        }
    }

    fn response_init_headers(&mut self, e: &'a Expression<'a>) {
        let Expression::ObjectExpression(o) = e else {
            self.err(
                e.span(),
                "the headers have to be written out at the call here, as `{ \"content-type\": \"text/html\" }`",
            );
            return;
        };
        for p in &o.properties {
            let ObjectPropertyKind::ObjectProperty(p) = p else {
                self.err(e.span(), "spreading into a header set is not supported");
                continue;
            };
            if p.key.static_name().is_none() {
                self.err(e.span(), "a computed header name is not supported");
                continue;
            }
            let got = self.tc_expr(&p.value, Some(&Ty::Str));
            self.check(p.value.span(), &got, &Ty::Str);
        }
    }

    /// An options object written out at the call, whose fields are all
    /// booleans from a known set.
    ///
    /// The compiler reads these at the call site rather than laying an object
    /// out, so what it accepts has to be exactly what it can read: a literal,
    /// with `true` or `false` against a name the standard has. A misspelled
    /// option that was quietly ignored is how a `fatal` decoder stops being
    /// fatal without anything saying so.
    fn check_flag_options(&mut self, e: &'a Expression<'a>, allowed: &[&str], what: &str) {
        let Expression::ObjectExpression(o) = e else {
            self.err(
                e.span(),
                format!("`{what}` options have to be written out here, as `{{ fatal: true }}`"),
            );
            return;
        };
        for p in &o.properties {
            let ObjectPropertyKind::ObjectProperty(p) = p else {
                self.err(e.span(), format!("`{what}` options take no spread"));
                continue;
            };
            let Some(name) = p.key.static_name() else {
                self.err(e.span(), format!("`{what}` options take a plain name"));
                continue;
            };
            if !allowed.contains(&name.as_ref()) {
                self.err(
                    e.span(),
                    format!("`{what}` has no `{name}` option; it takes {}", allowed.join(" and ")),
                );
                continue;
            }
            if !matches!(p.value, Expression::BooleanLiteral(_)) {
                self.err(e.span(), format!("`{name}` has to be written as `true` or `false` here"));
            }
        }
    }

    pub(super) fn tc_new(&mut self, n: &'a NewExpression<'a>) -> Ty {
        let Some(cname) = self.new_target(&n.callee, n.span) else { return Ty::Num };
        // The synthesised `AggregateError` inherits `Error`'s constructor,
        // which takes a message and would leave `errors` empty. Rather than
        // build one that quietly answers wrongly, say so: `Promise.any` is the
        // only thing that produces one.
        if cname == "AggregateError" && self.a.builtin_error {
            self.err(
                n.span,
                "`AggregateError` is only produced by `Promise.any` here; declare a                  class of your own to construct one directly",
            );
            return Ty::Class("AggregateError".into());
        }
        if cname == "Promise" {
            let t = match &n.type_arguments {
                Some(a) => self.resolve(&a.params[0]),
                None => Ty::Void,
            };
            let resolve = if t == Ty::Void {
                Ty::Fn(Box::new(crate::ty::FnTy { params: vec![], ret: Ty::Void }))
            } else {
                Ty::Fn(Box::new(crate::ty::FnTy { params: vec![t.clone()], ret: Ty::Void }))
            };
            // An executor may take `reject` as well. A lambda that only names
            // `resolve` still satisfies this, because a function of fewer
            // parameters is assignable to one of more; the lowering passes as
            // many arguments as the executor actually declares, since a
            // closure is called through a pointer and handing it one more than
            // it takes is undefined.
            let reject = Ty::Fn(Box::new(crate::ty::FnTy {
                params: vec![Ty::Class("Error".into())],
                ret: Ty::Void,
            }));
            let exec = Ty::Fn(Box::new(crate::ty::FnTy {
                params: vec![resolve, reject],
                ret: Ty::Void,
            }));
            match n.arguments.first().and_then(|a| a.as_expression()) {
                Some(e) => {
                    let got = self.tc_expr(e, Some(&exec));
                    self.check_assign(e.span(), &got, &exec);
                }
                None => self.err(n.span, "`new Promise` needs an executor"),
            }
            return Ty::Promise(Box::new(t));
        }
        if cname == "AbortController" {
            if !n.arguments.is_empty() {
                self.err(n.span, "`new AbortController` takes no arguments");
            }
            return Ty::Controller;
        }
        // `new TextDecoder(label, { fatal, ignoreBOM })`. The label is checked
        // at run time against the Encoding Standard's own table, because a
        // program may compute one; what is checked here is that it is a string
        // and that the options are the two flags the standard names.
        if cname == "TextDecoder" {
            if let Some(e) = n.arguments.first().and_then(|a| a.as_expression()) {
                let got = self.tc_expr(e, Some(&Ty::Str));
                if got.inner() != &Ty::Str {
                    self.err(e.span(), format!("a `TextDecoder` label is a string; this is a {got}"));
                }
            }
            if let Some(e) = n.arguments.get(1).and_then(|a| a.as_expression()) {
                self.check_flag_options(e, &["fatal", "ignoreBOM"], "TextDecoder");
            }
            if n.arguments.len() > 2 {
                self.err(n.span, "`new TextDecoder` takes a label and its options");
            }
            return Ty::TextDecoder;
        }
        // `new Date()` is the clock, `new Date(ms)` an instant, and
        // `new Date(y, mo, ...)` a local civil time. The string form is absent
        // for the reason `Date.parse` is: matching node means V8's own parser,
        // and answering NaN where node answers a number is a divergence.
        if cname == "Date" {
            let n_args = n.arguments.len();
            if n_args == 1 {
                if let Some(e) = n.arguments.first().and_then(|a| a.as_expression()) {
                    let got = self.tc_expr(e, Some(&Ty::Num));
                    if got.inner() == &Ty::Str {
                        self.err(
                            e.span(),
                            "`new Date(string)` is not built: parsing a date outside the ISO form is V8's own grammar, and answering NaN where node answers a number would be a divergence",
                        );
                    } else if got.inner() != &Ty::Num {
                        self.err(e.span(), format!("`new Date` takes a number of milliseconds; this is a {got}"));
                    }
                }
            } else {
                for arg in &n.arguments {
                    if let Some(e) = arg.as_expression() {
                        self.tc_expr(e, Some(&Ty::Num));
                    }
                }
                if n_args > 7 {
                    self.err(n.span, "`new Date` takes at most a year through milliseconds");
                }
            }
            return Ty::Date;
        }
        // `new Console(stdout, stderr)`. node also takes an options object;
        // that form needs `inspectOptions`, none of which are honoured, so it
        // is refused rather than accepted and ignored.
        if cname == "Console" {
            let n_args = n.arguments.len();
            if n_args == 0 || n_args > 2 {
                self.err(n.span, "`new Console` takes a stream to write to and optionally one for errors");
            }
            for arg in &n.arguments {
                if let Some(e) = arg.as_expression() {
                    let got = self.tc_expr(e, Some(&Ty::Stdio));
                    if got.inner() != &Ty::Stdio {
                        self.err(
                            e.span(),
                            format!("`new Console` takes a writable stream such as `process.stdout`; this is a {got}"),
                        );
                    }
                }
            }
            return Ty::Console;
        }
        if cname == "TextEncoder" {
            if !n.arguments.is_empty() {
                self.err(n.span, "`new TextEncoder` takes no arguments; it is always UTF-8");
            }
            return Ty::TextEncoder;
        }
        if cname == "Headers" {
            if !n.arguments.is_empty() {
                self.err(
                    n.span,
                    "`new Headers` takes no arguments here; set the fields you want on it",
                );
            }
            return Ty::Headers;
        }
        // `new ReadableStream({ start, pull, cancel })`. The underlying source
        // is an object literal whose fields are functions, written out at the
        // call: the names are read here, so a field this does not have is an
        // error naming it, and each function is checked against the signature
        // the standard gives it.
        //
        // Bytes, because that is what a body is and what `enqueue` takes. A
        // stream of anything else would have to infer its element from the
        // source, which is a different question and not one anything asks yet.
        if cname == "ReadableStream" {
            let elem = self.chunk_arg(n, 0, "ReadableStream");
            let ctl = Ty::StreamController(Box::new(elem.clone()));
            match n.arguments.first().and_then(|a| a.as_expression()) {
                Some(e) => self.stream_source(e, &ctl),
                None => self.err(
                    n.span,
                    "`new ReadableStream` needs a source here, as `{ pull(c) { ... } }`",
                ),
            }
            if let Some(e) = n.arguments.get(1).and_then(|a| a.as_expression()) {
                self.queuing_strategy(e);
            }
            if n.arguments.len() > 2 {
                self.err(n.span, "`new ReadableStream` takes a source and a strategy, and nothing after them");
            }
            return Ty::ReadableStream(Box::new(elem));
        }
        // The writable half, and the same shape: a literal of callbacks read at
        // the call, and a strategy whose high-water mark is what `desiredSize`
        // answers.
        if cname == "WritableStream" {
            let elem = self.chunk_arg(n, 0, "WritableStream");
            let ctl = Ty::WritableController;
            match n.arguments.first().and_then(|a| a.as_expression()) {
                Some(e) => self.stream_sink(e, &elem, &ctl),
                None => self.err(
                    n.span,
                    "`new WritableStream` needs a sink here, as `{ write(chunk) { ... } }`",
                ),
            }
            if let Some(e) = n.arguments.get(1).and_then(|a| a.as_expression()) {
                self.queuing_strategy(e);
            }
            if n.arguments.len() > 2 {
                self.err(n.span, "`new WritableStream` takes a sink and a strategy, and nothing after them");
            }
            return Ty::WritableStream(Box::new(elem));
        }
        // Bytes in and bytes out, for the same reason a `ReadableStream` is
        // bytes: a transform of anything else would have to infer both halves
        // from the transformer, which is a different question and not one
        // anything asks yet. The encoding streams are where a transform whose
        // halves differ comes from, and each of those is its own name.
        if cname == "TransformStream" {
            let takes = self.chunk_arg(n, 0, "TransformStream");
            let gives = self.chunk_arg(n, 1, "TransformStream");
            let ctl = Ty::TransformController(Box::new(gives.clone()));
            match n.arguments.first().and_then(|a| a.as_expression()) {
                Some(e) => self.stream_transformer(e, &takes, &ctl),
                None => self.err(
                    n.span,
                    "`new TransformStream` needs a transformer here, as `{ transform(chunk, c) { ... } }`",
                ),
            }
            for i in 1..3 {
                if let Some(e) = n.arguments.get(i).and_then(|a| a.as_expression()) {
                    self.queuing_strategy(e);
                }
            }
            if n.arguments.len() > 3 {
                self.err(n.span, "`new TransformStream` takes a transformer and two strategies, and nothing after them");
            }
            return Ty::TransformStream(Box::new(takes), Box::new(gives));
        }
        // The decoder already in `runtime/encoding.c` with the chunked path
        // turned on, so the label and the two flags are checked exactly as
        // `new TextDecoder`'s are.
        // `new ReadableStreamDefaultReader(stream)` and its writable twin,
        // which the standard has beside `getReader` and `getWriter` and which
        // are the same call: taking one locks the stream either way.
        if cname == "ReadableStreamDefaultReader" || cname == "WritableStreamDefaultWriter" {
            let readable = cname == "ReadableStreamDefaultReader";
            let what = if readable { "ReadableStream" } else { "WritableStream" };
            let mut elem = Ty::TypedArray(crate::ty::Prim::U8);
            match n.arguments.first().and_then(|a| a.as_expression()) {
                Some(e) => {
                    let got = self.tc_expr(e, None);
                    let ok = match (readable, got.inner()) {
                        (true, Ty::ReadableStream(t)) | (false, Ty::WritableStream(t)) => {
                            elem = (**t).clone();
                            true
                        }
                        _ => false,
                    };
                    if !ok {
                        self.err(e.span(), format!("`new {cname}` takes a `{what}`; this is a {got}"));
                    }
                }
                None => self.err(n.span, format!("`new {cname}` needs a `{what}` to lock")),
            }
            if n.arguments.len() > 1 {
                self.err(n.span, format!("`new {cname}` takes a stream and nothing else"));
            }
            return if readable {
                Ty::StreamReader(Box::new(elem))
            } else {
                Ty::StreamWriter(Box::new(elem))
            };
        }
        if cname == "TextDecoderStream" {
            if let Some(e) = n.arguments.first().and_then(|a| a.as_expression()) {
                let got = self.tc_expr(e, Some(&Ty::Str));
                self.check(e.span(), &got, &Ty::Str);
            }
            if let Some(e) = n.arguments.get(1).and_then(|a| a.as_expression()) {
                self.check_flag_options(e, &["fatal", "ignoreBOM"], "TextDecoderStream");
            }
            if n.arguments.len() > 2 {
                self.err(n.span, "`new TextDecoderStream` takes a label and its options, and nothing after them");
            }
            return Ty::TextDecoderStream;
        }
        // `new URL(input, base)`, and the free-standing query it carries.
        // Both take strings and nothing else: the record and array-of-pairs
        // forms of a `URLSearchParams` init are arguments the table cannot
        // spell, and each says so by name.
        if cname == "URL" || cname == "URLSearchParams" {
            let most = if cname == "URL" { 2 } else { 1 };
            for i in 0..most {
                if let Some(e) = n.arguments.get(i).and_then(|a| a.as_expression()) {
                    let got = self.tc_expr(e, Some(&Ty::Str));
                    if got.inner() != &Ty::Str {
                        self.err(
                            e.span(),
                            format!("`new {cname}` takes a string here; this is a {got}"),
                        );
                    }
                }
            }
            if cname == "URL" && n.arguments.is_empty() {
                self.err(n.span, "`new URL` needs a URL to parse");
            }
            if n.arguments.len() > most {
                self.err(
                    n.span,
                    format!("`new {cname}` takes {most} argument(s) here and was given {}", n.arguments.len()),
                );
            }
            return if cname == "URL" { Ty::Url } else { Ty::SearchParams };
        }
        if cname == "TextEncoderStream" {
            if !n.arguments.is_empty() {
                self.err(n.span, "`new TextEncoderStream` takes no arguments; it is always UTF-8");
            }
            return Ty::TextEncoderStream;
        }
        if cname == "Response" {
            // A string body or a byte one, which are the two forms the
            // standard's own body extraction produces and the two the runtime
            // can write. The second argument is `{ status, headers }`, which
            // is an object literal the runtime would have to be handed a
            // layout for; `response.headers.set(...)` is how a header is added
            // meanwhile, and it is what the specification's own mutable
            // `Headers` is for.
            if let Some(e) = n.arguments.first().and_then(|a| a.as_expression()) {
                let got = self.tc_expr(e, None);
                let ok = matches!(
                    got.inner(),
                    Ty::Str | Ty::TypedArray(_) | Ty::ReadableStream(_)
                );
                if !ok {
                    self.err(
                        e.span(),
                        format!(
                            "`new Response` takes a string, a `Uint8Array` or a `ReadableStream` body here; this is a {got}"
                        ),
                    );
                }
            }
            // `{ status, headers }`, written out at the call. The names are
            // read here rather than at run time, so a misspelling is an error
            // naming it rather than a default nobody asked for; the values are
            // ordinary expressions of the type each option takes.
            if let Some(e) = n.arguments.get(1).and_then(|a| a.as_expression()) {
                self.response_init(e);
            }
            if n.arguments.len() > 2 {
                self.err(n.span, "`new Response` takes a body and an init, and nothing after them");
            }
            return Ty::Response;
        }
        if let Some(p) = crate::ty::Prim::from_name(&cname) {
            // A length, and only a length. The other constructors JavaScript
            // has take a buffer or an array to copy, and neither exists here
            // yet; naming that is better than accepting one and quietly
            // producing an empty array of the wrong size.
            match n.arguments.first().and_then(|a| a.as_expression()) {
                Some(e) => {
                    let got = self.tc_expr(e, Some(&Ty::Num));
                    if got.inner() != &Ty::Num {
                        self.err(
                            e.span(),
                            format!("`new {}` takes a length; this is a {got}", p.name()),
                        );
                    }
                }
                None => self.err(n.span, format!("`new {}` needs a length", p.name())),
            }
            if n.arguments.len() > 1 {
                self.err(n.span, format!("`new {}` takes one argument here", p.name()));
            }
            return Ty::TypedArray(p);
        }
        if cname == "AbortSignal" {
            self.err(
                n.span,
                "an `AbortSignal` comes from an `AbortController`; `new AbortSignal` is not constructible",
            );
            return Ty::Signal;
        }
        if cname == "Map" || cname == "Set" {
            for arg in &n.arguments {
                if let Some(e) = arg.as_expression() {
                    self.tc_expr(e, None);
                }
            }
            let args: Vec<Ty> = match &n.type_arguments {
                Some(a) => a.params.iter().map(|p| self.resolve(p)).collect(),
                None => Vec::new(),
            };
            if cname == "Set" {
                let t = args.first().cloned().unwrap_or_else(|| {
                    self.err(n.span, "`new Set` needs a type argument here");
                    Ty::Num
                });
                return Ty::Set(Box::new(t));
            }
            if args.len() < 2 {
                self.err(n.span, "`new Map` needs two type arguments here");
                return Ty::Map(Box::new(Ty::Str), Box::new(Ty::Num));
            }
            return Ty::Map(Box::new(args[0].clone()), Box::new(args[1].clone()));
        }
        if cname == "Array" {
            let elem = match &n.type_arguments {
                Some(a) => self.resolve(&a.params[0]),
                None => Ty::Num,
            };
            for arg in &n.arguments {
                if let Some(e) = arg.as_expression() {
                    self.tc_expr(e, Some(&Ty::Num));
                }
            }
            return Ty::Array(Box::new(elem));
        }
        // The rest of the Streams Standard, named rather than unknown. A
        // program reaching for one is told what it is waiting on, which is the
        // difference between a gap and a typo.
        if let Some(why) = stream_not_built(&cname) {
            self.err(n.span, why.to_string());
            return Ty::Num;
        }
        let Some(info) = self.a.classes.get(&cname) else {
            if crate::api::has_surface(&cname) {
                self.err(n.span, format!("`{cname}` is declared but not implemented yet"));
            } else {
                self.err(n.span, format!("unknown class `{cname}`"));
            }
            return Ty::Num;
        };
        let params = info.ctor.clone().unwrap_or_default();
        let min = info.ctor_min;
        if n.arguments.len() < min || n.arguments.len() > params.len() {
            self.err(
                n.span,
                format!(
                    "`new {cname}` expects {}..{} argument(s), got {}",
                    min,
                    params.len(),
                    n.arguments.len()
                ),
            );
        }
        for (arg, want) in n.arguments.iter().zip(&params) {
            if let Some(e) = arg.as_expression() {
                let got = self.tc_expr(e, Some(want));
                self.check(e.span(), &got, want);
            }
        }
        Ty::Class(cname)
    }

    pub(super) fn tc_call(&mut self, c: &'a CallExpression<'a>) -> Ty {
        if matches!(&c.callee, Expression::Super(_)) {
            // `super(...)` runs the base constructor on the same object.
            let Some(FnKey::Ctor(cls)) = self.cur_fn.clone() else {
                self.err(c.span, "`super()` is only valid in a constructor");
                return Ty::Void;
            };
            let base = self.a.classes.get(&cls).and_then(|ci| ci.base.clone());
            let Some(base) = base else {
                self.err(c.span, format!("`{cls}` has no base class"));
                return Ty::Void;
            };
            let params = self.a.classes[&base].ctor.clone().unwrap_or_default();
            for (arg, want) in c.arguments.iter().zip(&params) {
                if let Some(e) = arg.as_expression() {
                    let got = self.tc_expr(e, Some(want));
                    self.check_assign(e.span(), &got, want);
                }
            }
            return Ty::Void;
        }
        if let Expression::StaticMemberExpression(m) = &c.callee {
            let prop = m.property.name.as_str().to_string();
            if matches!(&m.object, Expression::Super(_)) {
                // `super.m(...)` bypasses the vtable and calls the base body.
                let cls = match self.cur_fn.clone() {
                    Some(FnKey::Method(c, _)) | Some(FnKey::Ctor(c)) => c,
                    _ => {
                        self.err(m.span, "`super` is only valid inside a class");
                        return Ty::Num;
                    }
                };
                let base = self.a.classes.get(&cls).and_then(|ci| ci.base.clone());
                let Some(base) = base else {
                    self.err(m.span, format!("`{cls}` has no base class"));
                    return Ty::Num;
                };
                let Some(sig) = self.a.classes[&base].methods.get(&prop).cloned() else {
                    self.err(m.span, format!("`{base}` has no method `{prop}`"));
                    return Ty::Num;
                };
                for (arg, want) in c.arguments.iter().zip(&sig.params) {
                    if let Some(e) = arg.as_expression() {
                        let got = self.tc_expr(e, Some(want));
                        self.check_assign(e.span(), &got, want);
                    }
                }
                return sig.ret;
            }
            // `util.types.isDate(x)`, whose object is itself a member
            // expression rather than a namespace. The surface is named for the
            // pair, so nothing else has to know it is nested.
            if let Expression::StaticMemberExpression(outer) = &m.object {
                if let Some(Dep::Builtin(base)) = self.module_of(&outer.object) {
                    let nested = format!("{base}.{}", outer.property.name);
                    // `SURFACES` is per-file, so the table itself is what says
                    // whether this pair names one.
                    if crate::api::has_surface(&nested) {
                        let Some(entry) = crate::api::find(&nested, &prop) else {
                            self.err(m.span, format!("`{nested}.{prop}` is not supported"));
                            return Ty::Num;
                        };
                        if matches!(entry.lower, crate::api::Lower::Todo) {
                            self.err(
                                m.span,
                                format!("`{nested}.{prop}` is declared but not implemented yet"),
                            );
                            return Ty::Num;
                        }
                        let sg = entry.sig(&Ty::Void);
                        for arg in &c.arguments {
                            if let Some(e) = arg.as_expression() {
                                self.tc_expr(e, None);
                            }
                        }
                        return sg.ret;
                    }
                }
            }
            if let Some(dep) = self.module_of(&m.object) {
                return self.tc_module_call(dep, &prop, c, m.span);
            }
            if let Some(cls) = self.class_value(&m.object) {
                let Some(sg) = self.a.static_method(&cls, &prop) else {
                    return self.static_member_ty(&cls, &prop, m.span);
                };
                let what = format!("`{cls}.{prop}`");
                if c.arguments.len() < sg.min_args || c.arguments.len() > sg.params.len() {
                    self.err(
                        c.span,
                        format!("{what} takes {}..{} argument(s)", sg.min_args, sg.params.len()),
                    );
                }
                return self.tc_call_args(c, &sg.params, sg.ret, &what);
            }
            if let Some(g) = self.global_name(&m.object) {
                // The table is the inventory of the whole surface, including
                // what is declared and not built. Reaching one of those is an
                // error naming it rather than a member that is silently not
                // there, which is the difference between a gap and a mystery.
                if let Some(entry) = crate::api::find(&g, &prop) {
                    if matches!(entry.lower, crate::api::Lower::Todo) {
                        self.err(
                            m.span,
                            format!("`{g}.{prop}` is declared but not implemented yet"),
                        );
                        return (entry.ret)(&Ty::Void);
                    }
                }
                match g.as_str() {
                    // What `stringify` takes is any type at all and what it
                    // answers depends on which, so neither half is a line of
                    // table: this checks the argument is a type the walk can
                    // write, and `build.rs` emits the walk.
                    "JSON" if prop == "stringify" => return self.json_stringify(c, m.span),
                    // The members whose whole job is a counter or a label
                    // table come off the table like any other; only the ones
                    // that print their arguments are checked here, because
                    // what console refuses to print is part of its surface.
                    "console"
                        if crate::api::find("console", &prop).is_some_and(|m| {
                            matches!(m.lower, crate::api::Lower::Rt(..))
                        }) =>
                    {
                        let entry = crate::api::find("console", &prop).expect("checked");
                        let sg = entry.sig(&Ty::Void);
                        let n = c.arguments.len();
                        if !sg.variadic && n > sg.params.len() {
                            self.err(
                                c.span,
                                format!(
                                    "`console.{prop}` takes at most {} argument(s), got {n}",
                                    sg.params.len()
                                ),
                            );
                        }
                        for (arg, want) in c.arguments.iter().zip(&sg.params) {
                            if let Some(e) = arg.as_expression() {
                                self.tc_expr(e, Some(want));
                            }
                        }
                        return sg.ret;
                    }
                    "console"
                        if matches!(
                            prop.as_str(),
                            "log" | "error" | "warn" | "info" | "debug" | "dir"
                                | "group" | "groupCollapsed" | "assert"
                                | "table"
                        ) =>
                    {
                        for arg in &c.arguments {
                            if let Some(e) = arg.as_expression() {
                                let t = self.tc_expr(e, None);
                                // An array, an object and a tuple print
                                // through the `util.inspect` walk `build.rs`
                                // emits. What is left here is what has no
                                // written form yet, and each says so by name.
                                if matches!(
                                    t.inner(),
                                    Ty::TypedArray(_) | Ty::Class(_) | Ty::Void
                                ) {
                                    self.err(e.span(), format!("console.log cannot print a `{t}`"));
                                }
                            }
                        }
                        return Ty::Void;
                    }
                    "Array" if prop == "from" => {
                        let Some(e) = c.arguments.first().and_then(|a| a.as_expression()) else {
                            self.err(c.span, "`Array.from` needs an argument");
                            return Ty::Num;
                        };
                        let t = self.tc_expr(e, None);
                        return match t.inner() {
                            Ty::Array(x) | Ty::Iter(x) | Ty::Set(x) => Ty::Array(x.clone()),
                            Ty::Str => Ty::Array(Box::new(Ty::Str)),
                            other => {
                                self.err(e.span(), format!("`Array.from` cannot take a `{other}`"));
                                Ty::Num
                            }
                        };
                    }
                    "Number" => {
                        for arg in &c.arguments {
                            if let Some(e) = arg.as_expression() {
                                self.tc_expr(e, Some(&Ty::Num));
                            }
                        }
                        return match prop.as_str() {
                            "isInteger" | "isFinite" | "isNaN" | "isSafeInteger" => Ty::Bool,
                            "parseFloat" | "parseInt" => Ty::Num,
                            _ => {
                                self.err(m.span, format!("`Number.{prop}` is not supported"));
                                Ty::Num
                            }
                        };
                    }
                    "Object" => {
                        let Some(e) = c.arguments.first().and_then(|a| a.as_expression()) else {
                            self.err(c.span, format!("`Object.{prop}` needs an argument"));
                            return Ty::Num;
                        };
                        let t = self.tc_expr(e, None);
                        let Ty::Shape(i) = t.inner() else {
                            self.err(e.span(), format!("`Object.{prop}` needs an object, got `{t}`"));
                            return Ty::Num;
                        };
                        let sh = self.a.shapes[*i as usize].clone();
                        return match prop.as_str() {
                            "keys" => Ty::Array(Box::new(Ty::Str)),
                            "values" => {
                                let first = sh.fields.first().map(|f| f.ty.clone());
                                match first {
                                    Some(ft) if sh.fields.iter().all(|f| f.ty == ft) => {
                                        Ty::Array(Box::new(ft))
                                    }
                                    _ => {
                                        self.err(
                                            c.span,
                                            "`Object.values` needs every property to have the same type",
                                        );
                                        Ty::Num
                                    }
                                }
                            }
                            "entries" => {
                                let first = sh.fields.first().map(|f| f.ty.clone());
                                match first {
                                    Some(ft) if sh.fields.iter().all(|f| f.ty == ft) => {
                                        Ty::Array(Box::new(Ty::Tuple(vec![Ty::Str, ft])))
                                    }
                                    _ => {
                                        self.err(
                                            c.span,
                                            "`Object.entries` needs every property to have the same type",
                                        );
                                        Ty::Num
                                    }
                                }
                            }
                            _ => {
                                self.err(m.span, format!("`Object.{prop}` is not supported"));
                                Ty::Num
                            }
                        };
                    }
                    // `ReadableStream.from(iterable)` takes an iterable of
                    // anything and answers a stream of it, which is a chunk
                    // type this compiler would have to be given rather than
                    // read off a source.
                    "ReadableStream" if prop == "from" => {
                        self.err(
                            m.span,
                            "`ReadableStream.from` is not built yet; `new ReadableStream({ start(c) { ... } })` is what enqueues a known sequence",
                        );
                        return Ty::ReadableStream(Box::new(Ty::TypedArray(crate::ty::Prim::U8)));
                    }
                    // `URL.canParse` and `URL.parse`, which are the two ways
                    // to ask without a `try`. The second answers `null` rather
                    // than throwing, which is what makes it worth having.
                    "URL" if prop == "canParse" || prop == "parse" => {
                        for i in 0..2 {
                            if let Some(e) = c.arguments.get(i).and_then(|a| a.as_expression()) {
                                let got = self.tc_expr(e, Some(&Ty::Str));
                                self.check(e.span(), &got, &Ty::Str);
                            }
                        }
                        if c.arguments.is_empty() {
                            self.err(m.span, format!("`URL.{prop}` needs a URL"));
                        }
                        if c.arguments.len() > 2 {
                            self.err(m.span, format!("`URL.{prop}` takes a URL and a base"));
                        }
                        return if prop == "canParse" {
                            Ty::Bool
                        } else {
                            Ty::Url.opt_with(crate::ty::Nullish::NULL)
                        };
                    }
                    // Every `Date` static off the table, so adding one is
                    // a line in `src/api/date.rs` and nothing here.
                    "Date" => {
                        let Some(entry) = crate::api::find("Date", &prop) else {
                            self.err(m.span, format!("`Date.{prop}` is not a member of `Date`"));
                            return Ty::Num;
                        };
                        if matches!(entry.lower, crate::api::Lower::Todo) {
                            self.err(
                                m.span,
                                format!("`Date.{prop}` is declared but not implemented yet"),
                            );
                            return Ty::Num;
                        }
                        let sg = entry.sig(&Ty::Void);
                        let n = c.arguments.len();
                        if n < sg.min || (!sg.variadic && n > sg.params.len()) {
                            self.err(
                                c.span,
                                format!(
                                    "`Date.{prop}` takes {}..{} argument(s), got {n}",
                                    sg.min,
                                    sg.params.len()
                                ),
                            );
                        }
                        for (arg, want) in c.arguments.iter().zip(&sg.params) {
                            if let Some(e) = arg.as_expression() {
                                self.tc_expr(e, Some(want));
                            }
                        }
                        return sg.ret;
                    }
                    "Promise" => {
                        let arg = c.arguments.first().and_then(|a| a.as_expression());
                        return match prop.as_str() {
                            "all" => {
                                let t = arg.map(|e| self.tc_expr(e, None)).unwrap_or(Ty::Num);
                                match t {
                                    Ty::Array(inner) => match *inner {
                                        Ty::Promise(v) => Ty::Promise(Box::new(Ty::Array(v))),
                                        other => Ty::Promise(Box::new(Ty::Array(Box::new(other)))),
                                    },
                                    _ => {
                                        self.err(c.span, "`Promise.all` needs an array of promises");
                                        Ty::Num
                                    }
                                }
                            }
                            "resolve" => {
                                let t = arg.map(|e| self.tc_expr(e, None)).unwrap_or(Ty::Void);
                                Ty::Promise(Box::new(t))
                            }
                            // Nothing ever comes back out of a rejection, so
                            // there is no value type to name. `never` is
                            // assignable to whatever the context wanted.
                            "reject" => {
                                if let Some(e) = arg {
                                    self.tc_expr(e, None);
                                }
                                Ty::Promise(Box::new(Ty::Never))
                            }
                            "race" => {
                                let t = arg.map(|e| self.tc_expr(e, None)).unwrap_or(Ty::Num);
                                match t.inner() {
                                    Ty::Array(inner) => match inner.inner() {
                                        Ty::Promise(v) => Ty::Promise(v.clone()),
                                        other => Ty::Promise(Box::new(other.clone())),
                                    },
                                    _ => {
                                        self.err(c.span, "`Promise.race` needs an array of promises");
                                        Ty::Num
                                    }
                                }
                            }
                            "allSettled" => {
                                let t = arg.map(|e| self.tc_expr(e, None)).unwrap_or(Ty::Num);
                                match t.inner() {
                                    Ty::Array(inner) => {
                                        let v = match inner.inner() {
                                            Ty::Promise(v) => (**v).clone(),
                                            other => other.clone(),
                                        };
                                        let u = self.settled_union(v);
                                        Ty::Promise(Box::new(Ty::Array(Box::new(u))))
                                    }
                                    _ => {
                                        self.err(
                                            c.span,
                                            "`Promise.allSettled` needs an array of promises",
                                        );
                                        Ty::Num
                                    }
                                }
                            }
                            "withResolvers" => {
                                let t = match &c.type_arguments {
                                    Some(a) if !a.params.is_empty() => self.resolve(&a.params[0]),
                                    _ => {
                                        self.err(
                                            m.span,
                                            "`Promise.withResolvers` needs its value type \
                                             written out, as in \
                                             `Promise.withResolvers<number>()`: there is no \
                                             argument to infer it from",
                                        );
                                        Ty::Num
                                    }
                                };
                                let resolve = Ty::Fn(Box::new(crate::ty::FnTy {
                                    params: vec![t.clone()],
                                    ret: Ty::Void,
                                }));
                                let reject = Ty::Fn(Box::new(crate::ty::FnTy {
                                    params: vec![Ty::Class("Error".into())],
                                    ret: Ty::Void,
                                }));
                                let fields = vec![
                                    Field {
                                        name: "promise".into(),
                                        ty: Ty::Promise(Box::new(t)),
                                        repr: Repr::F64,
                                    },
                                    Field { name: "reject".into(), ty: reject, repr: Repr::F64 },
                                    Field { name: "resolve".into(), ty: resolve, repr: Repr::F64 },
                                ];
                                Ty::Shape(self.intern_shape(fields))
                            }
                            "any" => {
                                let t = arg.map(|e| self.tc_expr(e, None)).unwrap_or(Ty::Num);
                                if !self.a.classes.contains_key("AggregateError") {
                                    self.err(
                                        m.span,
                                        "`Promise.any` rejects with an `AggregateError`, and \
                                         this program declares an `Error` of its own, so there \
                                         is no `Error` to extend",
                                    );
                                    return Ty::Num;
                                }
                                match t.inner() {
                                    Ty::Array(inner) => match inner.inner() {
                                        Ty::Promise(v) => Ty::Promise(v.clone()),
                                        other => Ty::Promise(Box::new(other.clone())),
                                    },
                                    _ => {
                                        self.err(c.span, "`Promise.any` needs an array of promises");
                                        Ty::Num
                                    }
                                }
                            }
                            _ => {
                                self.err(m.span, format!("`Promise.{prop}` is not supported"));
                                Ty::Num
                            }
                        };
                    }
                    // The table is the whole of what these are, arity and
                    // lowering together. `Math` used to be two lists that did
                    // not agree: `log10` was declared as an intrinsic and
                    // refused here, because this one had never heard of it.
                    // Anything else with a static half joins by being declared,
                    // rather than by growing an arm of its own here.
                    "Math" | "String" => {
                        let surface = g.as_str();
                        let Some(member) = crate::api::find(surface, &prop) else {
                            self.err(m.span, format!("`{surface}.{prop}` is not supported"));
                            return Ty::Num;
                        };
                        if matches!(member.lower, crate::api::Lower::Todo) {
                            self.err(
                                m.span,
                                format!("`{surface}.{prop}` is declared and not built yet"),
                            );
                        }
                        let sig = member.sig(&Ty::Void);
                        let n = c.arguments.len();
                        let ok = if member.is_variadic {
                            n >= sig.min
                        } else {
                            n >= sig.min && n <= sig.params.len()
                        };
                        if !ok {
                            let want = if member.is_variadic {
                                format!("at least {}", sig.min)
                            } else if sig.min == sig.params.len() {
                                format!("{}", sig.min)
                            } else {
                                format!("{} to {}", sig.min, sig.params.len())
                            };
                            self.err(
                                c.span,
                                format!("`{surface}.{prop}` takes {want} argument(s)"),
                            );
                        }
                        // A variadic member repeats its last parameter, which
                        // is what lets one line describe any number of them.
                        for (i, arg) in c.arguments.iter().enumerate() {
                            if let Some(e) = arg.as_expression() {
                                let want = sig
                                    .params
                                    .get(i)
                                    .or_else(|| sig.params.last())
                                    .cloned()
                                    .unwrap_or(Ty::Num);
                                let t = self.tc_expr(e, Some(&want));
                                let fits = match &want {
                                    Ty::Array(_) => matches!(t.inner(), Ty::Array(_)),
                                    _ => t.is_num(),
                                };
                                if !fits {
                                    self.err(e.span(), format!("expected `{want}`, found `{t}`"));
                                }
                            }
                        }
                        return sig.ret;
                    }
                    _ => {}
                }
            }
            let obj = self.tc_expr(&m.object, None);
            let opt_call = m.optional || c.optional;
            if obj.is_opt() && !matches!(obj, Ty::Null | Ty::Undef) && !opt_call {
                self.err(m.span, format!("`{obj}` may be null; use `?.` or narrow it"));
            }
            // `a?.m()` is `undefined` when `a` is nullish.
            let make_opt = opt_call && obj.is_opt();
            let recv = obj.widen_lits().inner().clone();

            // Methods whose result type comes from a callback have to type the
            // callback first, so they are not in the signature table.
            if let Ty::Array(elem) = &recv {
                let e = (**elem).clone();
                match prop.as_str() {
                    "map" => {
                        let hint = Ty::Fn(Box::new(crate::ty::FnTy {
                            params: vec![e, Ty::Num],
                            ret: Ty::Never,
                        }));
                        let Some(cb) = c.arguments.first().and_then(|a| a.as_expression()) else {
                            self.err(c.span, "`map` needs a callback");
                            return Ty::Num;
                        };
                        let got = self.tc_expr(cb, Some(&hint));
                        let Ty::Fn(f) = got.inner() else {
                            self.err(cb.span(), "`map` needs a function");
                            return Ty::Num;
                        };
                        return Ty::Array(Box::new(f.ret.clone()));
                    }
                    "reduce" => {
                        let Some(init) = c.arguments.get(1).and_then(|a| a.as_expression()) else {
                            self.err(c.span, "`reduce` needs an initial value here");
                            return Ty::Num;
                        };
                        let acc = self.tc_expr(init, None);
                        let hint = Ty::Fn(Box::new(crate::ty::FnTy {
                            params: vec![acc.clone(), e, Ty::Num],
                            ret: acc.clone(),
                        }));
                        if let Some(cb) = c.arguments.first().and_then(|a| a.as_expression()) {
                            let got = self.tc_expr(cb, Some(&hint));
                            self.check_assign(cb.span(), &got, &hint);
                        }
                        return acc;
                    }
                    "find" => {
                        let hint = Ty::Fn(Box::new(crate::ty::FnTy {
                            params: vec![e.clone(), Ty::Num],
                            ret: Ty::Bool,
                        }));
                        if let Some(cb) = c.arguments.first().and_then(|a| a.as_expression()) {
                            let got = self.tc_expr(cb, Some(&hint));
                            self.check_assign(cb.span(), &got, &hint);
                        }
                        return e.opt();
                    }
                    _ => {}
                }
            }

            // `p.then(f)` is `await` through a different door: it becomes a
            // task that awaits `p` and calls `f`, so there is one suspension
            // mechanism rather than two. The chained promise is the task's own.
            if let Ty::Promise(v) = &recv {
                let value = (**v).clone();
                if prop == "then" {
                    let cb = Ty::Fn(Box::new(crate::ty::FnTy {
                        params: vec![value.clone()],
                        ret: Ty::Void,
                    }));
                    let Some(e) = c.arguments.first().and_then(|a| a.as_expression()) else {
                        self.err(m.span, "`then` takes a callback");
                        return Ty::Num;
                    };
                    if c.arguments.len() > 1 {
                        self.err(
                            m.span,
                            "`then` with a second callback is not supported; use                              `.catch(...)` after it, which is the same thing and                              reads better",
                        );
                        return Ty::Num;
                    }
                    let got = self.tc_expr(e, Some(&cb));
                    let Ty::Fn(f) = got.inner() else {
                        self.err(e.span(), format!("`then` takes a function, found `{got}`"));
                        return Ty::Num;
                    };
                    if f.params.len() > 1 {
                        self.err(e.span(), "`then`'s callback takes one argument");
                    }
                    if let Some(want) = f.params.first() {
                        if !self.compatible(&value, want) {
                            self.err(
                                e.span(),
                                format!("`then`'s callback takes `{want}`, but the                                          promise settles with `{value}`"),
                            );
                        }
                    }
                    return Ty::Promise(Box::new(f.ret.clone()));
                }
                if prop == "catch" {
                    let cb = Ty::Fn(Box::new(crate::ty::FnTy {
                        params: vec![Ty::Class("Error".into())],
                        ret: value.clone(),
                    }));
                    let Some(e) = c.arguments.first().and_then(|a| a.as_expression()) else {
                        self.err(m.span, "`catch` takes a handler");
                        return Ty::Num;
                    };
                    let got = self.tc_expr(e, Some(&cb));
                    let Ty::Fn(f) = got.inner() else {
                        self.err(e.span(), format!("`catch` takes a function, found `{got}`"));
                        return Ty::Num;
                    };
                    if f.params.len() > 1 {
                        self.err(e.span(), "`catch`'s handler takes one argument");
                    }
                    // TypeScript answers `Promise<T | U>` here. A union of two
                    // unrelated types has no single representation, so the
                    // handler has to answer with something the promise could
                    // already have settled with, and a mismatch is named.
                    //
                    // A handler answering with nothing used to be let through,
                    // which is how `p.catch(() => {})` on a `Promise<number>`
                    // compiled: the reaction then read a double the handler had
                    // never written and trapped on it. Where the promise itself
                    // settles with nothing there is nothing to answer with and
                    // `compatible` says so, so this needs no exception for it.
                    if !self.compatible(&f.ret, &value) {
                        let ret = f.ret.clone();
                        self.err(
                            e.span(),
                            format!(
                                "`catch`'s handler answers with `{ret}`, but the promise settles with `{value}`; a union of the two has no single representation here"
                            ),
                        );
                    }
                    return Ty::Promise(Box::new(value));
                }
                if prop == "finally" {
                    let cb = Ty::Fn(Box::new(crate::ty::FnTy { params: vec![], ret: Ty::Void }));
                    let Some(e) = c.arguments.first().and_then(|a| a.as_expression()) else {
                        self.err(m.span, "`finally` takes a callback");
                        return Ty::Num;
                    };
                    let got = self.tc_expr(e, Some(&cb));
                    let Ty::Fn(f) = got.inner() else {
                        self.err(e.span(), format!("`finally` takes a function, found `{got}`"));
                        return Ty::Num;
                    };
                    if !f.params.is_empty() {
                        self.err(e.span(), "`finally`'s callback takes no arguments");
                    }
                    return Ty::Promise(Box::new(value));
                }
            }

            if recv == Ty::Controller || recv == Ty::Signal {
                return self.tc_abort_method(&recv, &prop, c, m.span);
            }

            if let Ty::Group(t) = &recv {
                let elem = (**t).clone();
                match prop.as_str() {
                    "spawn" => {
                        // A thunk rather than a promise, so the group is what
                        // decides when the work starts. It starts it now,
                        // because calling an async function runs it to its
                        // first suspension point and that is what everything
                        // else here does.
                        let want = Ty::Fn(Box::new(crate::ty::FnTy {
                            params: vec![],
                            ret: Ty::Promise(Box::new(elem)),
                        }));
                        match c.arguments.first().and_then(|a| a.as_expression()) {
                            Some(e) => {
                                let got = self.tc_expr(e, Some(&want));
                                self.check_assign(e.span(), &got, &want);
                            }
                            None => self.err(m.span, "`spawn` needs a function to run"),
                        }
                        return Ty::Void;
                    }
                    "collect" => {
                        if !c.arguments.is_empty() {
                            self.err(m.span, "`collect` takes no arguments");
                        }
                        return Ty::Promise(Box::new(Ty::Array(Box::new(elem))));
                    }
                    _ => {
                        self.err(m.span, format!("`{recv}` has no method `{prop}`"));
                        return Ty::Num;
                    }
                }
            }

            // The same `{ value, done }` an async generator's `next()`
            // answers, because it is the same question: one more or the end.
            if let Ty::StreamReader(t) = &recv {
                if prop == "read" {
                    if !c.arguments.is_empty() {
                        self.err(
                            m.span,
                            "`read` with a view is the BYOB reader, which is not built yet",
                        );
                    }
                    let fields = vec![
                        Field { name: "value".into(), ty: (**t).clone().opt(), repr: Repr::F64 },
                        Field { name: "done".into(), ty: Ty::Bool, repr: Repr::F64 },
                    ];
                    let step = Ty::Shape(self.intern_shape(fields));
                    return Ty::Promise(Box::new(step));
                }
            }

            if let Ty::ReadableStream(t) = &recv {
                if prop == "getReader" && !c.arguments.is_empty() {
                    self.err(
                        m.span,
                        "`getReader({ mode: \"byob\" })` is the BYOB reader, which is not built yet: `read(view)` answers a view over the caller's own buffer, and that is the aliasing question `subarray` also waits on",
                    );
                    return Ty::StreamReader(t.clone());
                }
            }

            // `pipeThrough` is the one member of a stream whose answer depends
            // on its argument rather than on its receiver, so the table cannot
            // spell it: `ReadableStream<In>` through a `TransformStream<In,
            // Out>` is a `ReadableStream<Out>`, and the encoding streams are
            // transforms whose two halves differ.
            if let Ty::ReadableStream(t) = &recv {
                if prop == "pipeThrough" {
                    let elem = (**t).clone();
                    let Some(e) = c.arguments.first().and_then(|a| a.as_expression()) else {
                        self.err(m.span, "`pipeThrough` needs a transform to pipe through");
                        return Ty::ReadableStream(Box::new(elem));
                    };
                    let got = self.tc_expr(e, None);
                    let (takes, gives) = match got.inner() {
                        Ty::TransformStream(..) | Ty::TextDecoderStream | Ty::TextEncoderStream => {
                            (crate::api::in_of(&got), crate::api::out_of(&got))
                        }
                        other => {
                            self.err(
                                e.span(),
                                format!("`pipeThrough` takes a `TransformStream`, a `TextDecoderStream` or a `TextEncoderStream`; this is a {other}"),
                            );
                            return Ty::ReadableStream(Box::new(elem));
                        }
                    };
                    if takes != elem {
                        self.err(
                            e.span(),
                            format!("this transform takes a {takes} and the stream carries a {elem}"),
                        );
                    }
                    if c.arguments.len() > 1 {
                        self.err(m.span, "`pipeThrough` takes a transform and its options, and the options are not built yet");
                    }
                    return Ty::ReadableStream(Box::new(gives));
                }
            }

            // `decode(bytes, { stream: true })`. The option is read off the
            // literal at the call site, exactly as the constructor's two are,
            // so the second argument is an object here rather than the flag it
            // becomes.
            if recv == Ty::TextDecoder && prop == "decode" {
                if let Some(e) = c.arguments.first().and_then(|a| a.as_expression()) {
                    let want = Ty::TypedArray(crate::ty::Prim::U8);
                    let got = self.tc_expr(e, Some(&want));
                    self.check(e.span(), &got, &want);
                }
                if let Some(e) = c.arguments.get(1).and_then(|a| a.as_expression()) {
                    self.check_flag_options(e, &["stream"], "decode");
                }
                if c.arguments.len() > 2 {
                    self.err(m.span, "`decode` takes bytes and its options, and nothing after them");
                }
                return Ty::Str;
            }

            if let Ty::AsyncGen(t) = &recv {
                if prop == "next" {
                    if !c.arguments.is_empty() {
                        self.err(m.span, "`next` with an argument is not supported: nothing here reads what a `yield` is sent");
                    }
                    let fields = vec![
                        Field { name: "value".into(), ty: (**t).clone().opt(), repr: Repr::F64 },
                        Field { name: "done".into(), ty: Ty::Bool, repr: Repr::F64 },
                    ];
                    let step = Ty::Shape(self.intern_shape(fields));
                    return Ty::Promise(Box::new(step));
                }
                self.err(m.span, format!("`{recv}` has no method `{prop}`"));
                return Ty::Num;
            }

            if let Ty::Gen(t) = &recv {
                if prop == "next" {
                    if !c.arguments.is_empty() {
                        self.err(m.span, "`next` with an argument is not supported: nothing here reads what a `yield` is sent");
                    }
                    let fields = vec![
                        Field { name: "value".into(), ty: (**t).clone().opt(), repr: Repr::F64 },
                        Field { name: "done".into(), ty: Ty::Bool, repr: Repr::F64 },
                    ];
                    return Ty::Shape(self.intern_shape(fields));
                }
                self.err(m.span, format!("`{recv}` has no method `{prop}`"));
                return Ty::Num;
            }

            if let Ty::Iter(t) = &recv {
                if prop == "next" {
                    // `{ done: boolean; value: T | undefined }`
                    let fields = vec![
                        Field { name: "value".into(), ty: (**t).clone().opt(), repr: Repr::F64 },
                        Field { name: "done".into(), ty: Ty::Bool, repr: Repr::F64 },
                    ];
                    return Ty::Shape(self.intern_shape(fields));
                }
                self.err(m.span, format!("`{recv}` has no method `{prop}`"));
                return Ty::Num;
            }
            // Every receiver surface is in the table now, so this is the only
            // place a method's signature comes from. A type the table does not
            // name falls through to the arms below, which is where the
            // iterator, generator, promise and group methods still are.
            if let Some(sg) = crate::api::method(&recv, &prop).map(|m| m.sig(&recv)) {
                let n = c.arguments.len();
                if n < sg.min || (!sg.variadic && n > sg.params.len()) {
                    self.err(
                        c.span,
                        format!("`{prop}` takes {}..{} argument(s), got {n}", sg.min, sg.params.len()),
                    );
                }
                for (i, arg) in c.arguments.iter().enumerate() {
                    let Some(e) = arg.as_expression() else { continue };
                    match sg.params.get(i) {
                        Some(want) => {
                            let got = self.tc_expr(e, Some(want));
                            self.check_assign(e.span(), &got, want);
                        }
                        // Past the declared parameters, which is where a
                        // variadic member's arguments live. They still have to
                        // be typed: `build.rs` reads the type of each to decide
                        // how to write it, and one nobody typed is a literal
                        // with no layout.
                        None => {
                            self.tc_expr(e, None);
                        }
                    }
                }
                return if make_opt { sg.ret.opt() } else { sg.ret };
            }

            // A field holding a function is callable through the property that
            // names it. It is not a method: there is no receiver, and the call
            // goes through the closure the field holds.
            if let Some((ft, optional)) = self.callable_field(&recv, &prop) {
                for (arg, want) in c.arguments.iter().zip(&ft.params) {
                    if let Some(e) = arg.as_expression() {
                        let got = self.tc_expr(e, Some(want));
                        self.check_assign(e.span(), &got, want);
                    }
                }
                if c.arguments.len() != ft.params.len() {
                    self.err(
                        c.span,
                        format!(
                            "`{prop}` takes {} argument(s), given {}",
                            ft.params.len(),
                            c.arguments.len()
                        ),
                    );
                }
                // A field that may not hold a function has to be called with
                // `?.()`, and then the answer may be `undefined` too.
                if optional && !c.optional {
                    self.err(c.span, format!("`{prop}` may be undefined; call it with `?.()`"));
                }
                return if optional || make_opt { ft.ret.clone().opt() } else { ft.ret.clone() };
            }

            let Ty::Class(cname) = &recv else {
                self.err(m.span, format!("`{recv}` has no method `{prop}`"));
                return Ty::Num;
            };
            let Some(sig) = self.a.classes.get(cname).and_then(|ci| ci.methods.get(&prop)).cloned()
            else {
                self.err(m.span, format!("`{cname}` has no method `{prop}`"));
                return Ty::Num;
            };
            let what = format!("`{cname}.{prop}`");
            return self.tc_sig_call(c, &sig, &what);
        }

        if let Expression::Identifier(id) = &c.callee {
            let name = id.name.as_str().to_string();
            if let Some(sym) = self.sym_of(id) {
                if let Some((module, member)) = self.a.imports.get(&sym).cloned() {
                    let Some(sg) = crate::api::callable(&module, &member) else {
                        self.err(c.span, format!("`{module}.{member}` is not callable"));
                        return Ty::Num;
                    };
                    let n = c.arguments.len();
                    if n < sg.min || (!sg.variadic && n > sg.params.len()) {
                        self.err(c.span, format!("`{member}` takes {}..{} argument(s)", sg.min, sg.params.len()));
                    }
                    for (arg, want) in c.arguments.iter().zip(&sg.params) {
                        if let Some(e) = arg.as_expression() {
                            let got = self.tc_expr(e, Some(want));
                            self.check_assign(e.span(), &got, want);
                        }
                    }
                    return sg.ret;
                }
            }
            if self.sym_of(id).is_none() && name == "taskGroup" {
                return self.tc_task_group(c);
            }
            if self.sym_of(id).is_none() && name == "Array" {
                self.err(c.span, "call `Array.from(...)` rather than `Array(...)`");
                return Ty::Num;
            }
            if self.sym_of(id).is_none() {
                if let Some(entry) = crate::api::find("", &name) {
                    if matches!(entry.lower, crate::api::Lower::Todo) {
                        self.err(
                            c.span,
                            format!("`{name}` is declared but not implemented yet"),
                        );
                        return (entry.ret)(&Ty::Void);
                    }
                }
                if let Some(sg) = crate::api::callable("", &name) {
                    let n = c.arguments.len();
                    if n < sg.min || (!sg.variadic && n > sg.params.len()) {
                        self.err(c.span, format!("`{name}` takes {}..{} argument(s)", sg.min, sg.params.len()));
                    }
                    for (arg, want) in c.arguments.iter().zip(&sg.params) {
                        if let Some(e) = arg.as_expression() {
                            // `String(x)` accepts anything printable.
                            let hint = if name == "String" { None } else { Some(want) };
                            let got = self.tc_expr(e, hint);
                            if name != "String" {
                                self.check_assign(e.span(), &got, want);
                            }
                        }
                    }
                    return sg.ret;
                }
            }
            let shadowed = self.sym_of(id).is_some_and(|s| self.a.var_ty.contains_key(&s));
            if let Some(sig) = self.fn_sig(&name).cloned().filter(|_| !shadowed) {
                let what = format!("`{name}`");
                return self.tc_sig_call(c, &sig, &what);
            }
        }
        // Anything else must evaluate to a function value.
        let callee = self.tc_expr(&c.callee, None);
        let Ty::Fn(ft) = callee.inner().clone() else {
            self.err(c.span, format!("`{callee}` is not callable"));
            return Ty::Num;
        };
        // `f?.(x)` is the callee itself being the optional link, so a nullish
        // one is the answer rather than an error, and the answer is then
        // `undefined` on that branch.
        if callee.is_opt() && !c.optional {
            self.err(c.span, "this value may be null; narrow it before calling");
        }
        let ret = self.tc_call_args(c, &ft.params, ft.ret.clone(), "this function");
        if c.optional && callee.is_opt() { ret.opt() } else { ret }
    }

    /// Checks a call against a signature. Everything past the fixed parameters
    /// goes to the rest, so `f(a, b, c)` against `f(a, ...more)` checks `b`
    /// and `c` against the element type rather than against nothing.
    fn tc_sig_call(&mut self, c: &'a CallExpression<'a>, sig: &FnSig, what: &str) -> Ty {
        let fixed = if sig.rest { sig.params.len() - 1 } else { sig.params.len() };
        let Some(flat) = self.flat_args(c) else { return sig.ret.clone() };
        let n = flat.len();
        if n < sig.min_args {
            self.err(
                c.span,
                format!("{what} expects at least {} argument(s), got {n}", sig.min_args),
            );
        } else if !sig.rest && n > sig.params.len() {
            self.err(
                c.span,
                format!(
                    "{what} expects {}..{} argument(s), got {n}",
                    sig.min_args,
                    sig.params.len()
                ),
            );
        }
        let rest_elem = match sig.params.last() {
            Some(Ty::Array(e)) if sig.rest => Some((**e).clone()),
            _ => None,
        };
        for (i, arg) in flat.iter().enumerate() {
            let want = if i < fixed { sig.params.get(i).cloned() } else { rest_elem.clone() };
            match arg {
                Flat::Expr(e) => match want {
                    Some(w) => {
                        let got = self.tc_expr(e, Some(&w));
                        self.check_assign(e.span(), &got, &w);
                    }
                    None => {
                        self.tc_expr(e, None);
                    }
                },
                Flat::Spread(span, t) => {
                    if let Some(w) = want {
                        self.check_assign(*span, t, &w);
                    }
                }
            }
        }
        // The body returns `T` and the caller gets `Promise<T>`. Doing it here
        // rather than at each kind of call site is what makes an `async`
        // method behave like an `async` function, which it did not.
        if sig.is_generator {
            return if sig.is_async {
                Ty::AsyncGen(Box::new(sig.yields.clone()))
            } else {
                Ty::Gen(Box::new(sig.yields.clone()))
            };
        }
        if sig.is_async {
            return Ty::Promise(Box::new(sig.ret.clone()));
        }
        sig.ret.clone()
    }

    /// `taskGroup<T>(async (group) => { ... })`.
    ///
    /// One type parameter and a fixed shape. The body answers with the group's
    /// results, which is what `collect` produces, so there is no second type
    /// parameter for a body that answers with something else: that would be a
    /// wrong answer waiting to happen rather than a feature, and it is a
    /// compile error naming itself instead.
    fn tc_task_group(&mut self, c: &'a CallExpression<'a>) -> Ty {
        let elem = match &c.type_arguments {
            Some(a) if !a.params.is_empty() => self.resolve(&a.params[0]),
            _ => {
                self.err(
                    c.span,
                    "`taskGroup` needs its element type written out, as `taskGroup<number>(...)`: nothing here infers it from the body",
                );
                Ty::Num
            }
        };
        let results = Ty::Array(Box::new(elem.clone()));
        let want = Ty::Fn(Box::new(crate::ty::FnTy {
            params: vec![Ty::Group(Box::new(elem))],
            ret: Ty::Promise(Box::new(results.clone())),
        }));
        match c.arguments.first().and_then(|a| a.as_expression()) {
            Some(e) => {
                let got = self.tc_expr(e, Some(&want));
                self.check_assign(e.span(), &got, &want);
            }
            None => self.err(c.span, "`taskGroup` needs a body"),
        }
        if c.arguments.len() > 1 {
            self.err(c.span, "`taskGroup` takes one argument");
        }
        Ty::Promise(Box::new(results))
    }

    /// `controller.abort(reason)` and `signal.throwIfAborted()`.
    ///
    /// `abort` takes its reason rather than defaulting one. Node's default is
    /// a `DOMException` whose message reads "This operation was aborted" and
    /// bun's reads "The operation was aborted." -- there is no default this
    /// compiler could pick that agrees with both engines, and picking a third
    /// would be a divergence from each of them rather than a feature.
    fn tc_abort_method(
        &mut self,
        recv: &Ty,
        prop: &str,
        c: &'a CallExpression<'a>,
        span: Span,
    ) -> Ty {
        match (recv, prop) {
            (Ty::Controller, "abort") => {
                let want = Ty::Class("Error".into());
                match c.arguments.first().and_then(|a| a.as_expression()) {
                    Some(e) => {
                        let got = self.tc_expr(e, Some(&want));
                        self.check_assign(e.span(), &got, &want);
                    }
                    None => self.err(
                        span,
                        "`abort` needs a reason here: node and bun disagree about the default one, so there is no default that matches both",
                    ),
                }
                Ty::Void
            }
            (Ty::Signal, "throwIfAborted") => {
                if !c.arguments.is_empty() {
                    self.err(span, "`throwIfAborted` takes no arguments");
                }
                Ty::Void
            }
            _ => {
                self.err(span, format!("`{recv}` has no method `{prop}`"));
                Ty::Num
            }
        }
    }

    /// The arguments a call passes once a tuple spread is written out. A tuple
    /// has a length this compiler knows, so spreading one keeps the call the
    /// fixed-arity call it was; an array does not, and names itself instead of
    /// becoming a variadic ABI.
    fn flat_args(&mut self, c: &'a CallExpression<'a>) -> Option<Vec<Flat<'a>>> {
        let mut out = Vec::new();
        for arg in &c.arguments {
            match arg {
                Argument::SpreadElement(sp) => {
                    let t = self.tc_expr(&sp.argument, None);
                    match t.inner() {
                        Ty::Tuple(es) => {
                            for e in es {
                                out.push(Flat::Spread(sp.span, e.clone()));
                            }
                        }
                        other => {
                            self.err(
                                sp.span,
                                format!("a spread of `{other}` has no length this compiler knows; spread a tuple or pass the arguments"),
                            );
                            return None;
                        }
                    }
                }
                other => match other.as_expression() {
                    Some(e) => out.push(Flat::Expr(e)),
                    None => {
                        self.err(c.span, "this argument form is outside the supported subset");
                        return None;
                    }
                },
            }
        }
        Some(out)
    }

    fn tc_call_args(
        &mut self,
        c: &'a CallExpression<'a>,
        params: &[Ty],
        ret: Ty,
        what: &str,
    ) -> Ty {
        if c.arguments.len() != params.len() {
            self.err(
                c.span,
                format!("{what} expects {} argument(s), got {}", params.len(), c.arguments.len()),
            );
        }
        for (arg, want) in c.arguments.iter().zip(params) {
            if let Some(e) = arg.as_expression() {
                let got = self.tc_expr(e, Some(want));
                self.check_assign(e.span(), &got, want);
            } else {
                self.err(c.span, "spread arguments are not supported");
            }
        }
        ret
    }
}

/// The string a literal writes for a given property, when it writes one
/// directly. This is how an object literal says which member of a union it is.
/// The Streams Standard's remaining constructors, each with what it is waiting
/// on rather than a shrug.
///
/// Declaring the whole surface is what makes a gap countable, and the two
/// queuing strategies are the case that would otherwise be silently wrong: a
/// program writing `new CountQueuingStrategy({ highWaterMark: 4 })` and being
/// told the class is unknown learns nothing about `{ highWaterMark: 4 }` being
/// the thing to write instead.
fn stream_not_built(name: &str) -> Option<&'static str> {
    Some(match name {
        "ReadableStreamBYOBReader" | "ReadableByteStreamController"
        | "ReadableStreamBYOBRequest" => {
            "the BYOB reader is not built yet: `read(view)` answers a view over the caller's own buffer, which is the aliasing question `subarray` also waits on"
        }
        "CountQueuingStrategy" => {
            "`CountQueuingStrategy` is not built yet; write the strategy out as `{ highWaterMark: n }`, which is what a chunk counting as one already means here"
        }
        "ByteLengthQueuingStrategy" => {
            "`ByteLengthQueuingStrategy` is not built yet: a chunk counts as one here, and counting its bytes instead is the `size` a strategy would carry"
        }
        "CompressionStream" | "DecompressionStream" => {
            "the compression streams are not built yet; they need a deflate implementation this runtime does not have"
        }
        _ => return None,
    })
}
