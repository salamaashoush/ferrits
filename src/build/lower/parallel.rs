//! `parMap`, `parFor` and `parReduce`: the callback becomes a thread entry
//! point while the program compiles.
//!
//! What reaches `runtime/parallel.c` is a function pointer and a range. The
//! function is written here, one per call site, and its loop calls the lifted
//! lambda by name rather than through the closure, so LLVM inlines the body and
//! vectorises the loop exactly as it does for a `for` written out. An indirect
//! call per element would have cost the whole point of it.
//!
//! The kernel's shape is the same for all three, which is what lets one
//! runtime helper serve them:
//!
//! ```text
//! void ts.par.N(ptr closure, ptr src, ptr dst, i64 from, i64 to, i64 slot)
//! ```
//!
//! `parFor` leaves the two arrays null, and `parReduce` uses `dst` as the
//! partials: slice `k` reads its seed from `dst[k]`, folds its range into it,
//! and writes it back, and the caller folds the partials afterwards. That is
//! why `init` has to be the combining step's identity, which is rayon's
//! `reduce` contract and is why the name is not `reduce`.

use super::super::*;
use super::Cx;

/// Which of the three is being built, and so what the kernel's body is.
#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Map,
    For,
    Reduce,
}

pub fn map<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    build(b, cx, Kind::Map)
}

pub fn each<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    build(b, cx, Kind::For)
}

pub fn reduce<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    build(b, cx, Kind::Reduce)
}

/// The lifted name of a callback written at the call, and the captures it made.
///
/// Written at the call and nowhere else. A callback reached through a variable
/// is a closure whose function is not known here, and calling one indirectly
/// per element gives up the inlining this exists for; a named `function` has no
/// environment and so a different calling convention again. Both are refused by
/// name rather than compiled into something slower than the loop they replace.
fn lifted<'a>(
    b: &Builder<'a>,
    e: &'a Expression<'a>,
    what: &str,
) -> R<(String, crate::infer::Lambda)> {
    match e.without_parentheses() {
        Expression::ArrowFunctionExpression(f) if !f.r#async => {}
        Expression::FunctionExpression(f) if !f.r#async && !f.generator => {}
        // A coroutine, whose body parks rather than returns and whose
        // scheduler is the event loop a pool thread deliberately has none of.
        Expression::ArrowFunctionExpression(_) | Expression::FunctionExpression(_) => {
            return err(
                b.file,
                e.span(),
                format!(
                    "`{what}`'s body cannot be `async` or a generator: it runs on a pool \
                     thread, which has no event loop to suspend into. Await what it needs \
                     before the call"
                ),
            )
        }
        _ => {
            return err(
                b.file,
                e.span(),
                format!(
                    "`{what}`'s body has to be written at the call, as `(x) => ...` or \
                     `function (x) {{ ... }}`: it is compiled into a thread entry point \
                     rather than called through a value, which is what lets it inline"
                ),
            )
        }
    }
    let id = e.without_parentheses().node_id();
    let Some(lam) = b.a.lambdas.get(&(b.scope, id)).cloned() else {
        return err(b.file, e.span(), format!("`{what}`'s body could not be lifted"));
    };
    let name = lam.ll_name.trim_start_matches('@').to_string();
    Ok((name, lam))
}

/// Whether every variable the body captured is one several threads may read at
/// once.
///
/// The environment layout is known here, so this is the `Send` question
/// restricted to one closure and it needs no whole-program analysis. A number
/// and a boolean are copied into the environment and are not counted at all; a
/// typed array and a buffer are a pointer to bytes, and the kernel neither
/// takes a reference nor drops one, the call being a borrow for as long as it
/// runs and the calling thread holding the value throughout.
///
/// Everything else is refused by name. A string, an array, an object, a class
/// instance and a closure are all counted, and the count is a plain increment
/// by design: two threads reaching one would lose an update, which is a use
/// after free rather than a wrong number and is exactly the bug `--rc-check`
/// cannot find.
///
/// A captured variable the body *assigns* is refused whatever its type. It
/// lives in a heap cell the enclosing frame shares, so several threads writing
/// it is a race however small the value is.
fn sendable<'a>(b: &Builder<'a>, lam: &crate::infer::Lambda, span: Span, what: &str) -> R<()> {
    if lam.captures_this.is_some() {
        return err(
            b.file,
            span,
            format!("`{what}`'s body reads `this`, which belongs to the thread that wrote it"),
        );
    }
    for sym in &lam.captures {
        let name = b.graph.symbol_name(*sym).to_string();
        let ty = b.var_ty(*sym);
        if !capturable(&ty) {
            return err(
                b.file,
                span,
                format!(
                    "`{what}`'s body captures `{name}`, a `{}`, and a capture is owned rather \
                     than borrowed: the body takes a reference to it on every slice, and the \
                     positive reference-count path is a plain increment, so two of them lose \
                     an update. Bind it at module scope, which a body reads where it stands, \
                     or hand it to `parMap` or `parReduce` as the array",
                    b.a.show(&ty)
                ),
            );
        }
    }
    Ok(())
}

/// One body `tsllvm:parallel` will run on a pool thread, remembered until
/// every body in the program is built.
///
/// The check cannot happen where the call is lowered. `main` is built after
/// the functions it calls but the builder does not keep their bodies, and a
/// parallel body that calls one has to be read through that call: a recursive
/// `join` is the shape the whole fork-join half exists for, and refusing every
/// call was what made it impossible to write. So the call site records what it
/// needs and `Builder::check_parallel` walks the finished program.
pub struct ParBody {
    pub root: String,
    pub file: crate::loader::FileId,
    pub span: Span,
    pub what: &'static str,
}

impl<'a> Builder<'a> {
    /// What every parallel body touches, followed through the calls it makes.
    ///
    /// A pool thread has no event loop and shares the program's heap, so five
    /// things are refused wherever in the call graph they turn up:
    ///
    ///   - **assigning a module binding**, which is several threads writing
    ///     eight bytes with no atomic anywhere near them;
    ///   - **reading a counted one**, because using the value takes a
    ///     reference and the positive count path is a plain increment;
    ///   - **writing through a captured cell**, which is the same thing one
    ///     rung in: the cell is a location the frame and the closure share;
    ///   - **anything that can throw**, because an exception raised on a pool
    ///     thread has no handler above it and would leave the thread rather
    ///     than the call;
    ///   - **a call this walk cannot follow**: through a value, through a
    ///     vtable, or into a foreign function.
    ///
    /// A direct call to a function of the program's own *is* followed, which
    /// is the whole difference between this and what it replaced.
    pub fn check_parallel(&self, bodies: &[Body]) -> Option<crate::infer::Error> {
        let by_name: std::collections::HashMap<&str, &Body> =
            bodies.iter().map(|b| (b.name.trim_start_matches('@'), b)).collect();
        let globals: std::collections::HashMap<&str, (String, Ty)> = self
            .globals
            .iter()
            .map(|(sym, (name, ty, _))| {
                (name.as_str(), (self.graph.symbol_name(*sym).to_string(), ty.clone()))
            })
            .collect();
        for root in &self.par_bodies {
            if let Some(msg) = self.walk_parallel(&by_name, &globals, root) {
                return Some(crate::infer::Error { file: root.file, span: root.span, msg });
            }
        }
        None
    }

    fn walk_parallel(
        &self,
        by_name: &std::collections::HashMap<&str, &Body>,
        globals: &std::collections::HashMap<&str, (String, Ty)>,
        root: &ParBody,
    ) -> Option<String> {
        let what = root.what;
        let mut seen: std::collections::BTreeSet<String> = Default::default();
        let mut stack = vec![root.root.clone()];
        seen.insert(root.root.clone());
        // The chain a message names, so a refusal three calls deep says how it
        // got there rather than pointing at a function the reader did not
        // write at the call.
        let mut via: std::collections::BTreeMap<String, String> = Default::default();
        while let Some(name) = stack.pop() {
            let Some(body) = by_name.get(name.as_str()) else {
                // A body this walk cannot see is one the emitter writes rather
                // than the builder: a bound-method thunk or a witness table.
                // Neither can reach a global or a count.
                continue;
            };
            let here = match via.get(&name) {
                Some(v) if *v != root.root => format!(", reached through `{}`", show_fn(self, v)),
                _ => String::new(),
            };
            let where_ = here.as_str();
            for blk in &body.blocks {
                for st in &blk.stmts {
                    let (written, rv) = match &st.kind {
                        StmtKind::Assign(p, rv) => (Some(p), Some(rv)),
                        StmtKind::Eval(rv) => (None, Some(rv)),
                        _ => (None, None),
                    };
                    match written {
                        Some(Place::Global(g)) => {
                            let n = globals.get(g.as_str()).map_or(g.clone(), |(n, _)| n.clone());
                            return Some(format!(
                                "`{what}`'s body assigns `{n}`{}, which is one module binding \
                                 every slice would be writing at once. Give each slice an \
                                 element of its own, or fold with `parReduce`",
                                where_
                            ));
                        }
                        Some(Place::Cell(l)) => {
                            let n = body.locals[*l as usize]
                                .name
                                .clone()
                                .unwrap_or_else(|| "a captured variable".into());
                            return Some(format!(
                                "`{what}`'s body assigns `{n}`{}, which lives in a cell it \
                                 shares with the frame around it; every slice would be \
                                 writing the same eight bytes. Give each slice an element of \
                                 its own, or fold with `parReduce`",
                                where_
                            ));
                        }
                        _ => {}
                    }
                    let Some(rv) = rv else { continue };
                    for g in read_globals(rv) {
                        match globals.get(g.as_str()) {
                            Some((_, t)) if crossable(t) => {}
                            Some((n, t)) => {
                                return Some(format!(
                                    "`{what}`'s body reads `{n}`{}, a `{}`: using it takes a \
                                     reference, and the count is a plain increment, so two \
                                     slices lose an update. Read what the body needs out of \
                                     it before the call",
                                    where_,
                                    self.a.show(t)
                                ))
                            }
                            None => {}
                        }
                    }
                    if let RValue::Call { func, .. } = rv {
                        if let Some(next) = self.follow(func, &name, what, &mut via, where_) {
                            match next {
                                Ok(callee) => {
                                    if seen.insert(callee.clone()) {
                                        stack.push(callee);
                                    }
                                }
                                Err(msg) => return Some(msg),
                            }
                        }
                    }
                }
                if let Term::Call { func, .. } = &blk.term {
                    if let Some(next) = self.follow(func, &name, what, &mut via, where_) {
                        match next {
                            Ok(callee) => {
                                if seen.insert(callee.clone()) {
                                    stack.push(callee);
                                }
                            }
                            Err(msg) => return Some(msg),
                        }
                    }
                }
            }
        }
        None
    }

    /// The body a call reaches, the refusal where it reaches somewhere this
    /// walk cannot go, or nothing where there is no body behind it.
    fn follow(
        &self,
        func: &Callee,
        from: &str,
        what: &str,
        via: &mut std::collections::BTreeMap<String, String>,
        where_: &str,
    ) -> Option<Result<String, String>> {
        let refuse = |name: &str, why: &str| {
            Some(Err(format!(
                "`{what}`'s body calls {name}{}, and {why}. Write the step out in the body, \
                 or do it on one thread",
                where_
            )))
        };
        match func {
            Callee::Intrinsic(..) => None,
            // The mechanism itself. `ts_par_join` unwinds because the bodies
            // it runs may, and those bodies are roots of this walk in their
            // own right: a nested `join` is the shape the fork-join half
            // exists for, and refusing one because the helper under it can
            // throw would refuse every recursive algorithm there is.
            Callee::Runtime(
                "ts_par_join" | "ts_par_run" | "ts_par_scope_open" | "ts_par_scope_spawn"
                | "ts_par_scope_close" | "ts_par_width",
            ) => None,
            Callee::Runtime(n) => {
                let ok = crate::rt::find(n).is_some_and(|r| {
                    !r.unwinds()
                        && !r.flags.has(crate::rt::Flag::LOOP)
                        && !r.flags.has(crate::rt::Flag::UNKNOWN)
                });
                if ok {
                    return None;
                }
                let why = if crate::rt::find(n).is_some_and(|r| r.unwinds()) {
                    "it can throw: an exception raised on a pool thread has no handler above \
                     it, so it would leave the thread rather than the call"
                } else {
                    "it needs the event loop, which a pool thread deliberately has none of"
                };
                refuse(&format!("`{n}`"), why)
            }
            Callee::Static(n) | Callee::Lambda { func: n, .. } => {
                let callee = n.trim_start_matches('@').to_string();
                via.entry(callee.clone()).or_insert_with(|| from.to_string());
                Some(Ok(callee))
            }
            Callee::Closure(_) => refuse(
                "a function value",
                "what a parallel body touches is read off the bodies it reaches, which needs \
                 the call to name one",
            ),
            Callee::Virtual { class, .. } => refuse(
                &format!("a method of `{class}`"),
                "a virtual call names no one body, so what it touches cannot be read",
            ),
            Callee::Bound { .. } => refuse(
                "an interface method",
                "a call through a witness names no one body, so what it touches cannot be read",
            ),
            _ => refuse(
                "a foreign function",
                "what it touches is not this compiler's to read",
            ),
        }
    }
}

/// A lifted name under the name the program gave it.
fn show_fn(b: &Builder<'_>, ll: &str) -> String {
    b.a.fns
        .iter()
        .find(|(_, sig)| sig.ll_name.trim_start_matches('@') == ll)
        .map(|(n, _)| n.clone())
        .unwrap_or_else(|| ll.to_string())
}

/// Every module binding an rvalue reads, by name.
fn read_globals(rv: &RValue) -> Vec<String> {
    let mut out = Vec::new();
    let mut place = |p: &Place| {
        if let Place::Global(g) = p {
            out.push(g.clone());
        }
    };
    match rv {
        RValue::Load(p) => place(p),
        RValue::Use(o) | RValue::Len(o) | RValue::SumTag(o) => {
            if let Some(p) = o.place() {
                place(p);
            }
        }
        RValue::Binary(_, a, c) => {
            for o in [a, c] {
                if let Some(p) = o.place() {
                    place(p);
                }
            }
        }
        RValue::Call { args, .. } => {
            for o in args {
                if let Some(p) = o.place() {
                    place(p);
                }
            }
        }
        _ => {}
    }
    out
}

/// The name of a call that leaves this body for code the walk has not read.
///
/// A runtime helper that does not own the event loop is not one of those: it is
/// C this project wrote, it takes no reference of its own, and a pool thread
/// may call it. An intrinsic is one instruction.
fn callee_out(func: &Callee) -> Option<String> {
    match func {
        Callee::Intrinsic(..) => None,
        Callee::Runtime(n) => {
            // A helper that can throw is refused along with the rest, and for
            // a reason of its own: an exception raised on a pool thread has no
            // handler above it, so it would walk out of the thread rather than
            // out of the `parMap`. Carrying one back to the caller is what a
            // value crossing a thread would give, and nothing does yet.
            let ok = crate::rt::find(n).is_some_and(|r| {
                !r.unwinds()
                    && !r.flags.has(crate::rt::Flag::LOOP)
                    && !r.flags.has(crate::rt::Flag::UNKNOWN)
            });
            (!ok).then(|| (*n).to_string())
        }
        Callee::Static(n) | Callee::Lambda { func: n, .. } => {
            Some(n.trim_start_matches('@').to_string())
        }
        Callee::Closure(_) => Some("a function value".into()),
        Callee::Virtual { class, .. } => Some(format!("a method of `{class}`")),
        Callee::Bound { .. } => Some("an interface method".into()),
        _ => Some("a foreign function".into()),
    }
}

/// What a body may capture, which is narrower than what it may read.
///
/// A capture is copied into the closure's environment and the body binds it to
/// a local, which takes a reference: `--tsan` reported `ts_array_dup` from
/// several slices at once on a `parFor` whose output array was a `const` inside
/// a function. A module binding is not that. The body reads it where it stands
/// and the read is a plain load, which is why the two questions have different
/// answers and why this is a second predicate rather than the same one.
///
/// What a body may capture, which is now the same set it may read.
///
/// It was narrower. A capture is copied into the closure's environment and the
/// body binds it to a local, and binding one used to take a reference:
/// `--tsan` reported `ts_array_dup` from several slices at once on a `parFor`
/// whose output array was a `const` inside a function. `Body::env_borrowed`
/// and `rc::mark_env_borrows` are what removed the reference, so the question
/// is the same one again and this stays as the place it is asked.
fn capturable(t: &Ty) -> bool {
    crossable(t)
}

/// What several threads may hold at once: a value with no count, or one whose
/// bytes are what they are meant to be reading.
fn crossable(t: &Ty) -> bool {
    matches!(
        t.inner(),
        Ty::Num
            | Ty::Bool
            | Ty::BoolLit(_)
            | Ty::NumSet(_)
            | Ty::TypedArray(_)
            | Ty::ArrayBuffer
            | Ty::SharedArrayBuffer
    )
}

/// The element type of the array a `parMap` or a `parReduce` was given.
fn width_of<'a>(b: &Builder<'a>, t: &Ty, span: Span, what: &str) -> R<crate::ty::Prim> {
    match t.inner() {
        Ty::TypedArray(p) if !matches!(p, crate::ty::Prim::I64 | crate::ty::Prim::U64) => Ok(*p),
        Ty::TypedArray(p) => err(
            b.file,
            span,
            format!("`{what}` over a `{}` needs a body over bigints, which this does not build yet", p.name()),
        ),
        other => err(
            b.file,
            span,
            format!(
                "`{what}` needs a typed array, and this is a `{}`: the slices are ranges of \
                 one allocation, which is what lets several threads write it at once without \
                 a lock",
                b.a.show(other)
            ),
        ),
    }
}

fn build<'a>(b: &mut Builder<'a>, cx: Cx<'a>, kind: Kind) -> R<(RValue, Ty, Repr)> {
    let what = cx.name();
    let cb_index = if kind == Kind::For { 2 } else { if kind == Kind::Reduce { 2 } else { 1 } };
    let Some(cb_e) = cx.call.arguments.get(cb_index).and_then(|a| a.as_expression()) else {
        return err(b.file, cx.span, format!("`{what}` needs a body"));
    };
    let (fname, lam) = lifted(b, cb_e, what)?;
    sendable(b, &lam, cb_e.span(), what)?;

    // The closure itself, built where it is written so its captures are read
    // out of this frame. What crosses is the pointer; the kernel calls through
    // `Callee::Lambda`, which reads the environment out of it and calls the
    // lifted body by name.
    let (crv, ct, cr) = b.expr(cb_e)?;
    let closure = b.materialise(crv, ct.clone(), cr);
    // Building it put the lifted body in `extra`, and reading that body is the
    // other half of the `Send` question: a capture is not the only way a value
    // reaches a thread.
    // What the body touches is checked once every body in the program is
    // built, which is where a call into one can be followed. See `ParBody`.
    b.par_bodies.push(ParBody { root: fname.clone(), file: b.file, span: cb_e.span(), what });
    // The environment is alive for the whole call, so the body may read it
    // without a reference of its own. That promise is this lowering's to make
    // and nobody else's: the callback is written at the call, so the closure
    // has exactly one use, `closure` above holds it across `ts_par_run`, and
    // nothing the body can reach names it. Without it a captured array's count
    // was a non-atomic increment several slices ran at once, which is what
    // `--tsan` reported and what `rc::mark_env_borrows` now removes.
    if let Some(lifted) = b.extra.iter_mut().find(|x| x.name.trim_start_matches('@') == fname) {
        lifted.env_borrowed = true;
    }

    match kind {
        Kind::Map => build_map(b, cx, &fname, closure),
        Kind::For => build_for(b, cx, &fname, closure),
        Kind::Reduce => build_reduce(b, cx, &fname, ct, closure),
    }
}

fn build_map<'a>(
    b: &mut Builder<'a>,
    cx: Cx<'a>,
    fname: &str,
    closure: Operand,
) -> R<(RValue, Ty, Repr)> {
    let Some(src_e) = cx.call.arguments.first().and_then(|a| a.as_expression()) else {
        return err(b.file, cx.span, "`parMap` needs an array");
    };
    let (srv, sty, sr) = b.expr(src_e)?;
    let prim = width_of(b, &sty, src_e.span(), "parMap")?;
    let src = b.materialise(srv, sty, sr);
    let n = b.into_temp(RValue::Len(src.clone()), Ty::Num, Repr::Int);
    let out_ty = Ty::TypedArray(prim);
    // The output is allocated here, on the calling thread, and the slices write
    // ranges of it. Every element is written exactly once, so nothing about it
    // is shared beyond the bytes.
    let dst = b.rt_call(
        "ts_array_new",
        vec![
            Operand::Const(Const::Int(prim.size())),
            n.clone(),
            Operand::Const(Const::AnyOps(Ty::Num)),
        ],
        out_ty.clone(),
        Repr::F64,
    );
    let dst = b.materialise(dst, out_ty.clone(), Repr::F64);

    let name = kernel_name(b);
    let saved = b.swap_out();
    let built = kernel(b, &name, Kind::Map, Some(prim), fname);
    b.swap_in(saved);
    b.extra.push(built?);

    run(b, &name, closure, Some(src), Some(dst.clone()), n, None);
    Ok((RValue::Use(dst), out_ty, Repr::F64))
}

fn build_for<'a>(
    b: &mut Builder<'a>,
    cx: Cx<'a>,
    fname: &str,
    closure: Operand,
) -> R<(RValue, Ty, Repr)> {
    let Some(from_e) = cx.call.arguments.first().and_then(|a| a.as_expression()) else {
        return err(b.file, cx.span, "`parFor` needs a range");
    };
    let Some(to_e) = cx.call.arguments.get(1).and_then(|a| a.as_expression()) else {
        return err(b.file, cx.span, "`parFor` needs a range");
    };
    let (frv, ft, fr) = b.expr_as(from_e, &Ty::Num, Repr::Int)?;
    let from = b.materialise(frv, ft, fr);
    let (trv, tt, tr) = b.expr_as(to_e, &Ty::Num, Repr::Int)?;
    let to = b.materialise(trv, tt, tr);
    // The range is turned into a count and the kernel adds the base back, so
    // the runtime's slicing is the same arithmetic for all three.
    let n = b.into_temp(RValue::Binary(BinOp::Sub, to, from.clone()), Ty::Num, Repr::Int);

    let name = kernel_name(b);
    let saved = b.swap_out();
    let built = kernel(b, &name, Kind::For, None, fname);
    b.swap_in(saved);
    b.extra.push(built?);

    run(b, &name, closure, None, None, n, Some(from));
    Ok((RValue::Use(Operand::Const(Const::Undef)), Ty::Void, Repr::Int))
}

fn build_reduce<'a>(
    b: &mut Builder<'a>,
    cx: Cx<'a>,
    fname: &str,
    cb_ty: Ty,
    closure: Operand,
) -> R<(RValue, Ty, Repr)> {
    let Some(src_e) = cx.call.arguments.first().and_then(|a| a.as_expression()) else {
        return err(b.file, cx.span, "`parReduce` needs an array");
    };
    let Some(init_e) = cx.call.arguments.get(1).and_then(|a| a.as_expression()) else {
        return err(b.file, cx.span, "`parReduce` needs the identity of its combining step");
    };
    let (srv, sty, sr) = b.expr(src_e)?;
    let prim = width_of(b, &sty, src_e.span(), "parReduce")?;
    let src = b.materialise(srv, sty, sr);
    let n = b.into_temp(RValue::Len(src.clone()), Ty::Num, Repr::Int);
    let (irv, it, ir) = b.expr_as(init_e, &Ty::Num, Repr::F64)?;
    let init = b.materialise(irv, it, ir);

    // One partial per slice, seeded with the identity. A slice that never runs
    // leaves its seed there, and folding an identity in changes nothing, which
    // is the whole of why `init` has to be one.
    let w = b.rt_call("ts_par_width", vec![], Ty::Num, Repr::F64);
    let w = b.materialise(w, Ty::Num, Repr::F64);
    let parts_ty = Ty::TypedArray(crate::ty::Prim::F64);
    let wi = b.to_int(w);
    let parts = b.rt_call(
        "ts_array_new",
        vec![
            Operand::Const(Const::Int(crate::ty::Prim::F64.size())),
            wi.clone(),
            Operand::Const(Const::AnyOps(Ty::Num)),
        ],
        parts_ty.clone(),
        Repr::F64,
    );
    let parts = b.materialise(parts, parts_ty, Repr::F64);
    let Some(parts_l) = parts.local() else {
        return err(b.file, cx.span, "`parReduce`'s partials need a local");
    };
    fill(b, parts_l, wi.clone(), init.clone());

    let name = kernel_name(b);
    let saved = b.swap_out();
    let built = kernel(b, &name, Kind::Reduce, Some(prim), fname);
    b.swap_in(saved);
    b.extra.push(built?);

    run(b, &name, closure.clone(), Some(src), Some(parts), n, None);

    // The partials folded with the same step, on this thread. `W` is small and
    // the fold is the one place the answer stops being per slice.
    let acc = b.temp(Ty::Num, Repr::F64);
    b.emit(StmtKind::Assign(Place::Local(acc), RValue::Use(init)));
    let i = b.temp(Ty::Num, Repr::Int);
    b.emit(StmtKind::Assign(Place::Local(i), RValue::Use(Operand::Const(Const::Int(0)))));
    let head = b.fresh();
    let body = b.fresh();
    let exit = b.fresh();
    b.terminate(Term::Goto(head));
    b.start(head);
    let c = b.into_temp(
        RValue::Binary(BinOp::Lt, Operand::Copy(Place::Local(i)), wi),
        Ty::Bool,
        Repr::Int,
    );
    b.terminate(Term::If { cond: c, then: body, else_: exit });
    b.start(body);
    let e = b.into_temp(
        RValue::Load(Place::Index {
            base: parts_l,
            index: Box::new(Operand::Copy(Place::Local(i))),
        }),
        Ty::Num,
        Repr::F64,
    );
    let step = b.into_temp(
        RValue::Call {
            func: Callee::Closure(closure),
            args: vec![Operand::Copy(Place::Local(acc)), e],
        },
        Ty::Num,
        Repr::F64,
    );
    b.emit(StmtKind::Assign(Place::Local(acc), RValue::Use(step)));
    let next = b.into_temp(
        RValue::Binary(BinOp::Add, Operand::Copy(Place::Local(i)), Operand::Const(Const::Int(1))),
        Ty::Num,
        Repr::Int,
    );
    b.emit(StmtKind::Assign(Place::Local(i), RValue::Use(next)));
    b.terminate(Term::Goto(head));
    b.start(exit);
    let _ = cb_ty;
    Ok((RValue::Use(Operand::Copy(Place::Local(acc))), Ty::Num, Repr::F64))
}

/// `for (i = 0; i < n; i++) a[i] = v`, written out because the partials are
/// not something the program named.
fn fill<'a>(b: &mut Builder<'a>, arr: crate::mir::LocalId, n: Operand, v: Operand) {
    let i = b.temp(Ty::Num, Repr::Int);
    b.emit(StmtKind::Assign(Place::Local(i), RValue::Use(Operand::Const(Const::Int(0)))));
    let head = b.fresh();
    let body = b.fresh();
    let exit = b.fresh();
    b.terminate(Term::Goto(head));
    b.start(head);
    let c = b.into_temp(
        RValue::Binary(BinOp::Lt, Operand::Copy(Place::Local(i)), n),
        Ty::Bool,
        Repr::Int,
    );
    b.terminate(Term::If { cond: c, then: body, else_: exit });
    b.start(body);
    b.emit(StmtKind::Assign(
        Place::Index { base: arr, index: Box::new(Operand::Copy(Place::Local(i))) },
        RValue::Use(v),
    ));
    let next = b.into_temp(
        RValue::Binary(BinOp::Add, Operand::Copy(Place::Local(i)), Operand::Const(Const::Int(1))),
        Ty::Num,
        Repr::Int,
    );
    b.emit(StmtKind::Assign(Place::Local(i), RValue::Use(next)));
    b.terminate(Term::Goto(head));
    b.start(exit);
}

fn kernel_name(b: &Builder<'_>) -> String {
    format!("ts.par.{}", b.extra.len())
}

fn run<'a>(
    b: &mut Builder<'a>,
    name: &str,
    closure: Operand,
    src: Option<Operand>,
    dst: Option<Operand>,
    n: Operand,
    base: Option<Operand>,
) {
    let count = b.coerce(n, Ty::Num, Repr::Int, Repr::F64);
    let base = match base {
        Some(o) => b.coerce(o, Ty::Num, Repr::Int, Repr::F64),
        None => Operand::Const(Const::F64(0f64.to_bits())),
    };
    let src = src.unwrap_or(Operand::Const(Const::Undef));
    let dst = dst.unwrap_or(Operand::Const(Const::Undef));
    let call = b.rt_call(
        "ts_par_run",
        vec![Operand::Const(Const::FnRef(name.to_string())), closure, src, dst, count, base],
        Ty::Void,
        Repr::Int,
    );
    b.emit(StmtKind::Eval(call));
}

/// The body the pool threads run, one per call site.
///
/// Nothing in the module names it, so it is reached by the `Const::FnRef` in
/// the `ts_par_run` call, which is what `mir::reachable_bodies` walks: the same
/// route a coroutine body takes out of its spawner.
fn kernel<'a>(
    b: &mut Builder<'a>,
    name: &str,
    kind: Kind,
    prim: Option<crate::ty::Prim>,
    fname: &str,
) -> R<Body> {
    // Both arrays are pointer-shaped whether this kind uses them or not: the
    // runtime's signature is fixed, and a `parFor` whose unused slots were
    // typed `number` would have put them in the floating-point registers and
    // read every argument after them out of the wrong place.
    let elem = prim.map(Ty::TypedArray).unwrap_or(Ty::Undef);
    b.body = Body::new(name.to_string(), (Ty::Void, Repr::Int));
    b.vars.clear();
    let clo = b.body.new_local(Ty::Undef, Repr::F64, Some("closure".into()));
    let src = b.body.new_local(elem.clone(), Repr::F64, Some("src".into()));
    let dst = b.body.new_local(
        match kind {
            Kind::Reduce => Ty::TypedArray(crate::ty::Prim::F64),
            Kind::Map => elem,
            Kind::For => Ty::Undef,
        },
        Repr::F64,
        Some("dst".into()),
    );
    let from = b.body.new_local(Ty::Num, Repr::Int, Some("from".into()));
    let to = b.body.new_local(Ty::Num, Repr::Int, Some("to".into()));
    let slot = b.body.new_local(Ty::Num, Repr::Int, Some("slot".into()));
    let base = b.body.new_local(Ty::Num, Repr::Int, Some("base".into()));
    b.body.params = vec![clo, src, dst, from, to, slot, base];

    let entry = b.fresh();
    b.reachable.clear();
    b.start_entry(entry);

    let acc = b.body.new_local(Ty::Num, Repr::F64, Some("acc".into()));
    if kind == Kind::Reduce {
        b.emit(StmtKind::Assign(
            Place::Local(acc),
            RValue::Load(Place::Index {
                base: dst,
                index: Box::new(Operand::Copy(Place::Local(slot))),
            }),
        ));
    }

    let i = b.body.new_local(Ty::Num, Repr::Int, Some("i".into()));
    b.emit(StmtKind::Assign(Place::Local(i), RValue::Use(Operand::Copy(Place::Local(from)))));
    let head = b.fresh();
    let body = b.fresh();
    let exit = b.fresh();
    b.terminate(Term::Goto(head));

    b.start(head);
    let c = b.into_temp(
        RValue::Binary(BinOp::Lt, Operand::Copy(Place::Local(i)), Operand::Copy(Place::Local(to))),
        Ty::Bool,
        Repr::Int,
    );
    b.terminate(Term::If { cond: c, then: body, else_: exit });

    b.start(body);
    let call_lam = |b: &mut Builder<'a>, args: Vec<Operand>| -> Operand {
        let rv = RValue::Call {
            func: Callee::Lambda {
                func: fname.to_string(),
                closure: Operand::Copy(Place::Local(clo)),
            },
            args,
        };
        b.into_temp(rv, Ty::Num, Repr::F64)
    };
    match kind {
        Kind::Map => {
            let raw = b.into_temp(
                RValue::Load(Place::Index {
                    base: src,
                    index: Box::new(Operand::Copy(Place::Local(i))),
                }),
                Ty::Num,
                prim.map(|p| p.repr()).unwrap_or(Repr::F64),
            );
            let x = b.to_f64(raw);
            let y = call_lam(b, vec![x]);
            let stored = b.to_elem(prim.expect("a map has a width"), y);
            b.emit(StmtKind::Assign(
                Place::Index { base: dst, index: Box::new(Operand::Copy(Place::Local(i))) },
                RValue::Use(stored),
            ));
        }
        Kind::For => {
            // The runtime always slices `0..n`, so the index the body sees is
            // that plus where the range began.
            let idx = b.into_temp(
                RValue::Binary(
                    BinOp::Add,
                    Operand::Copy(Place::Local(i)),
                    Operand::Copy(Place::Local(base)),
                ),
                Ty::Num,
                Repr::Int,
            );
            let x = b.coerce(idx, Ty::Num, Repr::Int, Repr::F64);
            let _ = call_lam(b, vec![x]);
        }
        Kind::Reduce => {
            let raw = b.into_temp(
                RValue::Load(Place::Index {
                    base: src,
                    index: Box::new(Operand::Copy(Place::Local(i))),
                }),
                Ty::Num,
                prim.map(|p| p.repr()).unwrap_or(Repr::F64),
            );
            let x = b.to_f64(raw);
            let y = call_lam(b, vec![Operand::Copy(Place::Local(acc)), x]);
            b.emit(StmtKind::Assign(Place::Local(acc), RValue::Use(y)));
        }
    }
    let next = b.into_temp(
        RValue::Binary(BinOp::Add, Operand::Copy(Place::Local(i)), Operand::Const(Const::Int(1))),
        Ty::Num,
        Repr::Int,
    );
    b.emit(StmtKind::Assign(Place::Local(i), RValue::Use(next)));
    b.terminate(Term::Goto(head));

    b.start(exit);
    if kind == Kind::Reduce {
        b.emit(StmtKind::Assign(
            Place::Index { base: dst, index: Box::new(Operand::Copy(Place::Local(slot))) },
            RValue::Use(Operand::Copy(Place::Local(acc))),
        ));
    }
    b.terminate(Term::Return(None));
    Ok(std::mem::replace(&mut b.body, Body::new(String::new(), (Ty::Void, Repr::Int))))
}

// ------------------------------------------------------------- fork-join
//
// `join(a, b)` and `scope((s) => ...)`, which are the primitive the three
// above could have been written on. What they share with them is the thunk:
// a compiler-emitted body per call site whose whole job is to call one lifted
// lambda and put its answer where the runtime was told to look.
//
// The thunk exists because a task carries a closure and a lifted lambda takes
// an environment. `Callee::Lambda` is what turns one into the other, and it
// needs the closure in a register rather than in a struct the runtime would
// have to be told the layout of.

/// `void ts.thunk.N(ptr closure, ptr out)`: call the lambda, store the answer.
///
/// `out` is null where the body answers nothing, which `scope`'s tasks do and
/// `join`'s halves may.
fn thunk<'a>(b: &mut Builder<'a>, name: &str, fname: &str, ret: &Ty) -> R<Body> {
    b.body = Body::new(name.to_string(), (Ty::Void, Repr::Int));
    b.vars.clear();
    let clo = b.body.new_local(Ty::Undef, Repr::F64, Some("closure".into()));
    let out = b.body.new_local(Ty::TypedArray(crate::ty::Prim::F64), Repr::F64, Some("out".into()));
    b.body.params = vec![clo, out];
    let entry = b.fresh();
    b.reachable.clear();
    b.start_entry(entry);
    let rv = RValue::Call {
        func: Callee::Lambda {
            func: fname.to_string(),
            closure: Operand::Copy(Place::Local(clo)),
        },
        args: Vec::new(),
    };
    if matches!(ret, Ty::Void | Ty::Never) {
        b.emit(StmtKind::Eval(rv));
    } else {
        // Through a one-element `Float64Array`, which is a pointer and a
        // payload and needs no layout the runtime has to be told: what crosses
        // is a `double`, and every answer a body may give is one until a
        // counted value can be held by two threads.
        let v = b.into_temp(rv, Ty::Num, Repr::F64);
        b.emit(StmtKind::Assign(
            Place::Index { base: out, index: Box::new(Operand::Const(Const::Int(0))) },
            RValue::Use(v),
        ));
    }
    b.terminate(Term::Return(None));
    Ok(std::mem::replace(&mut b.body, Body::new(String::new(), (Ty::Void, Repr::Int))))
}

/// What a parallel body may answer.
///
/// A number, or nothing. Anything else is a value the thread that ran the body
/// made and the thread that reads it did not, which is the whole of what a
/// shared reference count is for and is not built.
fn answerable<'a>(b: &Builder<'a>, t: &Ty, span: Span, what: &str) -> R<()> {
    if matches!(t.inner(), Ty::Num | Ty::Void | Ty::Never | Ty::Bool) {
        return Ok(());
    }
    err(
        b.file,
        span,
        format!(
            "`{what}`'s body answers a `{}`, and what comes back from another thread has to \
             be a number: a counted value made on one thread and read on another needs a \
             count both may touch, which this compiler does not build yet. Write the answer \
             into an element of a typed array instead",
            b.a.show(t)
        ),
    )
}

/// One half of a `join`, or one `spawn`: the closure, its thunk, and the
/// one-element array its answer lands in.
fn half<'a>(
    b: &mut Builder<'a>,
    cb_e: &'a Expression<'a>,
    what: &'static str,
) -> R<(Operand, String, Ty, Option<Operand>)> {
    let (fname, lam) = lifted(b, cb_e, what)?;
    sendable(b, &lam, cb_e.span(), what)?;
    let (crv, ct, cr) = b.expr(cb_e)?;
    let closure = b.materialise(crv, ct.clone(), cr);
    b.par_bodies.push(ParBody { root: fname.clone(), file: b.file, span: cb_e.span(), what });
    if let Some(lifted) = b.extra.iter_mut().find(|x| x.name.trim_start_matches('@') == fname) {
        lifted.env_borrowed = true;
    }
    let ret = match ct.inner() {
        Ty::Fn(f) => f.ret.clone(),
        _ => Ty::Void,
    };
    answerable(b, &ret, cb_e.span(), what)?;
    let name = format!("ts.thunk.{}", b.extra.len());
    let saved = b.swap_out();
    let built = thunk(b, &name, &fname, &ret);
    b.swap_in(saved);
    b.extra.push(built?);
    let slot = if matches!(ret.inner(), Ty::Void | Ty::Never) {
        None
    } else {
        let one = b.rt_call(
            "ts_array_new",
            vec![
                Operand::Const(Const::Int(crate::ty::Prim::F64.size())),
                Operand::Const(Const::Int(1)),
                Operand::Const(Const::AnyOps(Ty::Num)),
            ],
            Ty::TypedArray(crate::ty::Prim::F64),
            Repr::F64,
        );
        Some(b.materialise(one, Ty::TypedArray(crate::ty::Prim::F64), Repr::F64))
    };
    Ok((closure, name, ret, slot))
}

pub fn join<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let Some(a_e) = cx.call.arguments.first().and_then(|a| a.as_expression()) else {
        return err(b.file, cx.span, "`join` needs two bodies");
    };
    let Some(b_e) = cx.call.arguments.get(1).and_then(|a| a.as_expression()) else {
        return err(b.file, cx.span, "`join` needs two bodies");
    };
    let (ca, ta, ra, sa) = half(b, a_e, "join")?;
    let (cb, tb, rb, sb) = half(b, b_e, "join")?;
    let null = Operand::Const(Const::Undef);
    let call = b.rt_call(
        "ts_par_join",
        vec![
            Operand::Const(Const::FnRef(ta)),
            ca,
            sa.clone().unwrap_or_else(|| null.clone()),
            Operand::Const(Const::FnRef(tb)),
            cb,
            sb.clone().unwrap_or_else(|| null.clone()),
        ],
        Ty::Void,
        Repr::Int,
    );
    b.emit(StmtKind::Eval(call));

    // The pair, read back out of the two slots. A body that answers nothing
    // puts `undefined` in its half, which is what its declared `void` is.
    let items = vec![ra.clone(), rb.clone()];
    let Some(&shape) = b.a.tuple_shape.get(&items) else {
        return err(b.file, cx.span, "`join`'s pair has no layout");
    };
    let mut read = |slot: Option<Operand>, t: &Ty| -> Operand {
        match slot {
            Some(o) => {
                let l = o.local().expect("a slot is a local");
                let rv = RValue::Load(Place::Index {
                    base: l,
                    index: Box::new(Operand::Const(Const::Int(0))),
                });
                b.into_temp(rv, Ty::Num, Repr::F64)
            }
            None => {
                let _ = t;
                Operand::Const(Const::Undef)
            }
        }
    };
    let va = read(sa, &ra);
    let vb = read(sb, &rb);
    let rv = RValue::Tuple { items: vec![va, vb], shape };
    Ok((rv, Ty::Tuple(items), Repr::F64))
}

pub fn scope<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let Some(body_e) = cx.call.arguments.first().and_then(|a| a.as_expression()) else {
        return err(b.file, cx.span, "`scope` needs a body");
    };
    // The scope is opened first and handed to the body as its one argument,
    // and closed after it returns, which is what makes leaving the scope wait.
    let open = b.rt_call("ts_par_scope_open", vec![], Ty::ParScope, Repr::F64);
    let sc = b.materialise(open, Ty::ParScope, Repr::F64);
    let want = Ty::Fn(Box::new(crate::ty::FnTy::new(vec![Ty::ParScope], Ty::Void)));
    let (crv, ct, cr) = b.expr_as(body_e, &want, Repr::F64)?;
    let cb = b.materialise(crv, ct, cr);
    let call = b.indirect_call(Callee::Closure(cb), vec![sc.clone()], Ty::Void, Repr::Int);
    b.emit(StmtKind::Eval(call));
    let close = b.rt_call("ts_par_scope_close", vec![sc], Ty::Void, Repr::Int);
    b.emit(StmtKind::Eval(close));
    Ok((RValue::Use(Operand::Const(Const::Undef)), Ty::Void, Repr::Int))
}

pub fn spawn<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let sc = cx.receiver(b)?;
    let Some(cb_e) = cx.call.arguments.first().and_then(|a| a.as_expression()) else {
        return err(b.file, cx.span, "`spawn` needs a body");
    };
    let (closure, tname, _, slot) = half(b, cb_e, "spawn")?;
    let call = b.rt_call(
        "ts_par_scope_spawn",
        vec![
            sc,
            Operand::Const(Const::FnRef(tname)),
            closure,
            slot.unwrap_or(Operand::Const(Const::Undef)),
        ],
        Ty::Void,
        Repr::Int,
    );
    b.emit(StmtKind::Eval(call));
    Ok((RValue::Use(Operand::Const(Const::Undef)), Ty::Void, Repr::Int))
}

/// `configure({ threads, stackSize, name })`, read at the call and handed over
/// as three arguments.
///
/// Written out at the call for the reason every options bag in this compiler
/// is: what reaches the runtime is the three values rather than a layout it
/// would have to be told, and a key nobody meant is a compile error naming it.
pub fn configure<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let opts = cx.call.arguments.first().and_then(|a| a.as_expression());
    if opts.is_none() {
        return err(b.file, cx.span, "`configure` needs its options: `{ threads }`");
    }
    // A key nobody meant is a compile error naming it. `option_as` reads the
    // one it was asked for and says nothing about the rest, so a misspelling
    // would otherwise be a setting that silently did not happen.
    if let Some(Expression::ObjectExpression(o)) = opts.map(|e| e.without_parentheses()) {
        const KEYS: &[&str] = &["threads", "stackSize", "name"];
        for prop in &o.properties {
            let ObjectPropertyKind::ObjectProperty(prop) = prop else {
                return err(b.file, cx.span, "`configure` takes no spread");
            };
            match prop.key.static_name() {
                Some(n) if KEYS.contains(&n.as_ref()) => {}
                Some(n) => {
                    return err(
                        b.file,
                        prop.span,
                        format!("`configure` has no `{n}` option; it takes {}", KEYS.join(", ")),
                    )
                }
                None => return err(b.file, cx.span, "`configure` takes a plain name"),
            }
        }
    }
    let zero = Operand::Const(Const::F64(0f64.to_bits()));
    let threads = b.option_as(opts, "threads", &Ty::Num, Repr::F64, cx.span)?;
    let stack = b.option_as(opts, "stackSize", &Ty::Num, Repr::F64, cx.span)?;
    let name = b.option_as(opts, "name", &Ty::Str, Repr::F64, cx.span)?;
    let rv = b.rt_call(
        "ts_par_configure",
        vec![
            threads.unwrap_or_else(|| zero.clone()),
            stack.unwrap_or(zero),
            name.unwrap_or(Operand::Const(Const::Undef)),
        ],
        Ty::Bool,
        Repr::Int,
    );
    // The answer is whether it was in time, and a program that configures too
    // late has a pool of the wrong shape rather than an error it can see. So
    // the answer is thrown away here and the refusal is at the call: a
    // `configure` that is not the first thing a program does is a mistake this
    // compiler cannot spot, and one it can is worth more than a boolean.
    b.emit(StmtKind::Eval(rv));
    Ok((RValue::Use(Operand::Const(Const::Undef)), Ty::Void, Repr::Int))
}
