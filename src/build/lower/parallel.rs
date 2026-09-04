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

/// What the lifted body itself does, which is the half `sendable` cannot see.
///
/// A top-level binding a function body reads is a module global rather than a
/// capture, so `lam.captures` is empty for the shape every kernel actually has:
/// `parFor(0, n, (i) => { out[i] = src[i]! * 2 })` over two `const` arrays
/// captures nothing at all and reaches both through `@g.out` and `@g.src`.
///
/// Reading one is a plain load and several threads may do it. Three things may
/// not, and each is a compile error naming what it found:
///
///   - **writing one**, which is several threads writing eight bytes with no
///     atomic anywhere near them;
///   - **reading a counted one**, because whatever the body then does with the
///     value takes a reference, and the positive reference-count path is a
///     plain increment by design: two threads lose an update, which is a use
///     after free rather than a wrong number;
///   - **calling out of the body**, because this walk stops at the call and
///     the callee may do either of the first two. Following the call graph is
///     what would relax it, and a runtime helper that neither counts nor needs
///     the event loop is already allowed.
fn thread_safe<'a>(b: &Builder<'a>, fname: &str, span: Span, what: &str) -> R<()> {
    let Some(body) = b.extra.iter().find(|x| x.name.trim_start_matches('@') == fname) else {
        return Ok(());
    };
    // The emitted symbol back to the name the program wrote, so a message
    // names `total` rather than `g.total`.
    let globals: std::collections::HashMap<&str, (String, Ty)> = b
        .globals
        .iter()
        .map(|(sym, (name, ty, _))| {
            (name.as_str(), (b.graph.symbol_name(*sym).to_string(), ty.clone()))
        })
        .collect();
    let shown = |g: &str| -> String {
        globals.get(g).map(|(n, _)| n.clone()).unwrap_or_else(|| g.to_string())
    };
    let mut trouble: Option<String> = None;
    let mut note = |msg: String| {
        if trouble.is_none() {
            trouble = Some(msg);
        }
    };
    // A function under the name the program gave it rather than the symbol the
    // emitter made, which is the same courtesy the globals get above.
    let source_name = |ll: &str| -> String {
        b.a.fns
            .iter()
            .find(|(_, sig)| sig.ll_name.trim_start_matches('@') == ll)
            .map(|(n, _)| n.clone())
            .unwrap_or_else(|| ll.to_string())
    };
    let called = |name: String| {
        let name = source_name(&name);
        format!(
            "`{what}`'s body calls `{name}`, and what a parallel body may touch is \
             checked by reading the body itself, which stops at a call. Write the step \
             out in the body, or do it on one thread"
        )
    };
    for blk in &body.blocks {
        for st in &blk.stmts {
            let (written, rv) = match &st.kind {
                StmtKind::Assign(p, rv) => (Some(p), Some(rv)),
                StmtKind::Eval(rv) => (None, Some(rv)),
                _ => (None, None),
            };
            match written {
                Some(Place::Global(g)) => note(format!(
                    "`{what}`'s body assigns `{}`, which is one module binding every \
                     slice would be writing at once. Give each slice an element of its \
                     own, or fold with `parReduce`",
                    shown(g)
                )),
                // A captured variable the body writes lives in a heap cell the
                // frame around it shares, so every slice would be writing the
                // same eight bytes. Reading one is a load and is fine, which is
                // why this is about the write and not about the capture: a
                // parameter a closure names is in a cell whether the body
                // writes it or not.
                Some(Place::Cell(l)) => {
                    let n = body.locals[*l as usize].name.clone();
                    note(format!(
                        "`{what}`'s body assigns `{}`, which lives in a cell it shares \
                         with the frame around it; every slice would be writing the same \
                         eight bytes. Give each slice an element of its own, or fold with \
                         `parReduce`",
                        n.unwrap_or_else(|| "a captured variable".into())
                    ));
                }
                _ => {}
            }
            if let Some(rv) = rv {
                for g in read_globals(rv) {
                    match globals.get(g.as_str()) {
                        Some((_, t)) if crossable(t) => {}
                        Some((n, t)) => note(format!(
                            "`{what}`'s body reads `{n}`, a `{}`: using it takes a \
                             reference, and the count is a plain increment, so two \
                             slices lose an update. Read what the body needs out of it \
                             before the call",
                            b.a.show(t)
                        )),
                        None => {}
                    }
                }
                if let RValue::Call { func, .. } = rv {
                    if let Some(name) = callee_out(func) {
                        note(called(name));
                    }
                }
            }
        }
        if let Term::Call { func, .. } = &blk.term {
            if let Some(name) = callee_out(func) {
                note(called(name));
            }
        }
    }
    match trouble {
        Some(msg) => err(b.file, span, msg),
        None => Ok(()),
    }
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
    thread_safe(b, &fname, cb_e.span(), what)?;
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
