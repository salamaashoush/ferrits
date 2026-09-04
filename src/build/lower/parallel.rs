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
    /// A fold whose step is built in rather than written at the call, which is
    /// what lets its kernel be arithmetic with no call per element.
    Fold(Fold),
}

/// Which built-in step, and so what a slice's partial means.
///
/// Every one of these is `parReduce` with the step and the identity supplied,
/// and the caller's fold over the partials is the same step again. What
/// differs between them is one arm here and one arm in `combine`.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Fold {
    Sum,
    Min,
    Max,
    /// How many elements the predicate holds at.
    Count,
    /// Whether it holds at one, and whether it holds at all of them. Both stop
    /// as soon as the answer is settled, which they may because a boolean does
    /// not depend on which slice settled it.
    Any,
    All,
    /// The lowest index it holds at, or -1. `rayon::find_first` rather than
    /// `find_any`: what a program prints has to be the same twice.
    FindIndex,
}

impl Fold {
    fn of(name: &str) -> Option<Fold> {
        Some(match name {
            "parSum" => Fold::Sum,
            "parMin" => Fold::Min,
            "parMax" => Fold::Max,
            "parCount" => Fold::Count,
            "parAny" => Fold::Any,
            "parAll" => Fold::All,
            "parFindIndex" => Fold::FindIndex,
            _ => return None,
        })
    }

    /// Whether the call carries a predicate over each element.
    fn takes_predicate(self) -> bool {
        !matches!(self, Fold::Sum | Fold::Min | Fold::Max)
    }

    /// What a slice that saw nothing contributes, which is also what the
    /// caller's fold starts from. Every one of these is the step's identity,
    /// which is what makes a slice that never ran cost nothing.
    fn identity(self) -> f64 {
        match self {
            Fold::Sum | Fold::Count => 0.0,
            Fold::Min => f64::INFINITY,
            Fold::Max => f64::NEG_INFINITY,
            Fold::Any => 0.0,
            Fold::All => 1.0,
            Fold::FindIndex => -1.0,
        }
    }

    /// Whether the answer is a boolean rather than a number.
    fn is_bool(self) -> bool {
        matches!(self, Fold::Any | Fold::All)
    }

    /// While what holds of the accumulator does this slice have more to do.
    ///
    /// `parAny` is done at its first hit and `parAll` at its first miss, and
    /// neither answer depends on which slice got there. `parFindIndex` stops
    /// at its own first hit too, which is subtler and is still exact: a slice
    /// walks its range upwards, so nothing after the first hit could be lower,
    /// and the caller takes the least over the slices. That is what keeps
    /// `find_first`'s answer while paying `find_any`'s price.
    fn keep_going(self) -> Option<(BinOp, f64)> {
        match self {
            Fold::Any => Some((BinOp::Ne, 1.0)),
            Fold::All => Some((BinOp::Ne, 0.0)),
            Fold::FindIndex => Some((BinOp::Lt, 0.0)),
            _ => None,
        }
    }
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

/// The seven whose step this compiler supplies. Which one is the member's own
/// name, so one lowering serves them all and a name with no arm is a compile
/// error here rather than a member that quietly did something else.
pub fn fold<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let Some(f) = Fold::of(cx.name()) else {
        return err(b.file, cx.span, format!("`{}` has no fold behind it", cx.name()));
    };
    build(b, cx, Kind::Fold(f))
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
    /// Module bindings the call site handed to the threads before it, whose
    /// counts are the encoding's negative half from then on. The walk allows
    /// these where it would otherwise refuse them.
    pub shared: Vec<String>,
}

impl<'a> Builder<'a> {
    /// What every parallel body touches, followed through the calls it makes.
    ///
    /// A pool thread has no event loop and shares the program's heap, so four
    /// things are refused wherever in the call graph they turn up:
    ///
    ///   - **assigning a module binding**, which is several threads writing
    ///     eight bytes with no atomic anywhere near them;
    ///   - **reading a counted one**, because using the value takes a
    ///     reference and the positive count path is a plain increment;
    ///   - **writing through a captured cell**, which is the same thing one
    ///     rung in: the cell is a location the frame and the closure share;
    ///   - **a call this walk cannot follow**: through a value, through a
    ///     vtable, or into a foreign function.
    ///
    /// A direct call to a function of the program's own *is* followed, which
    /// is the whole difference between this and what it replaced.
    ///
    /// Throwing was the fifth and is not one any more. Every kernel and every
    /// thunk calls the body under a landing pad, so an exception raised
    /// anywhere under one stops on the thread that raised it and is raised
    /// again on the thread that started the call.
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
                        if root.shared.contains(&g) {
                            continue;
                        }
                        match globals.get(g.as_str()) {
                            Some((_, t)) if crossable(t) => {}
                            Some((n, t)) => {
                                let advice = if shareable(t) {
                                    "the call handing it over reads the body itself, which \
                                     stops at a call, so read it in the body rather than \
                                     through one"
                                } else {
                                    "read what the body needs out of it before the call"
                                };
                                return Some(format!(
                                    "`{what}`'s body reads `{n}`{}, a `{}`: using it takes a \
                                     reference, and the count is a plain increment, so two \
                                     slices lose an update. {advice}",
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
            // A helper that unwinds is allowed, `ts_par_join` and the rest of
            // the mechanism included. The pad in the kernel takes whatever it
            // raises, so what is left to refuse is the event loop.
            Callee::Runtime(n) => {
                let ok = crate::rt::find(n).is_some_and(|r| {
                    !r.flags.has(crate::rt::Flag::LOOP)
                        && !r.flags.has(crate::rt::Flag::UNKNOWN)
                });
                if ok {
                    return None;
                }
                refuse(
                    &format!("`{n}`"),
                    "it needs the event loop, which a pool thread deliberately has none of",
                )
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
    // A fold with its step built in takes no body at all, so there is nothing
    // to lift, nothing to check and no closure to hand over.
    if let Kind::Fold(f) = kind {
        if !f.takes_predicate() {
            return build_fold(b, cx, f, None, Operand::Const(Const::Undef));
        }
    }
    let cb_index = match kind {
        Kind::For | Kind::Reduce => 2,
        _ => 1,
    };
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
    let shared = share_globals(b, &fname);
    b.par_bodies.push(ParBody {
        root: fname.clone(),
        file: b.file,
        span: cb_e.span(),
        what,
        shared,
    });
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
        Kind::Fold(f) => build_fold(b, cx, f, Some(&fname), closure),
    }
}

/// The element type of an ordinary `Array` a `parMap` may run over, where it
/// has one.
///
/// A string and nothing else so far. Its elements are pointers rather than a
/// width, so the kernel counts as it reads and writes rather than converting
/// to a double and back; what makes that sound is the same thing that makes a
/// string cross a port, which is that the count is shared before the pool is
/// woken and atomic from then on.
fn counted_elem(t: &Ty) -> Option<Ty> {
    match t.inner() {
        Ty::Array(e) if matches!(e.inner(), Ty::Str) => Some((**e).clone()),
        _ => None,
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
    if let Some(elem) = counted_elem(&sty) {
        let src = b.materialise(srv, sty, sr);
        let min = split_min(b, &cx, 2)?;
        return map_counted(b, fname, closure, src, elem, min);
    }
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

    let min = split_min(b, &cx, 2)?;
    run(b, &name, closure, Some(src), Some(dst.clone()), n, None, min);
    Ok((RValue::Use(dst), out_ty, Repr::F64))
}

/// `parMap` over an array whose elements are counted.
///
/// Two things differ from the typed-array path and both are the count. The
/// array is handed to the threads before the pool is woken, exactly as a
/// counted module binding a body reads is, so every dup and drop of an element
/// from then on is atomic; and the kernel reads a pointer rather than a width,
/// so what the body is given is a reference the counting pass takes and gives
/// back rather than a double.
///
/// The output is fresh and each slice writes its own range of it, so the store
/// into a slot releases the zero that was there and nothing is written twice.
/// A string the body *made* is one thread's until the wait at the end of the
/// call hands it over, which is the same move an error out of a parallel body
/// makes.
fn map_counted<'a>(
    b: &mut Builder<'a>,
    fname: &str,
    closure: Operand,
    src: Operand,
    elem: Ty,
    min: Operand,
) -> R<(RValue, Ty, Repr)> {
    let n = b.into_temp(RValue::Len(src.clone()), Ty::Num, Repr::Int);
    let arr_ty = Ty::Array(Box::new(elem.clone()));
    let dst = b.rt_call(
        "ts_array_new",
        vec![
            // Every element is a pointer, so eight bytes.
            Operand::Const(Const::Int(8)),
            n.clone(),
            Operand::Const(Const::AnyOps(elem.clone())),
        ],
        arr_ty.clone(),
        Repr::F64,
    );
    let dst = b.materialise(dst, arr_ty.clone(), Repr::F64);

    // Before the pool is woken, and on this thread: sharing is one store and
    // doing it from inside the body would be the slices racing to write the
    // same word. `ts_share_array` walks the elements too, which is what a
    // `string[]` needs.
    let share = b.rt_call("ts_share_array", vec![src.clone()], Ty::Void, Repr::Int);
    b.emit(StmtKind::Eval(share));

    let name = kernel_name(b);
    let saved = b.swap_out();
    let built = counted_kernel(b, &name, &elem, fname);
    b.swap_in(saved);
    b.extra.push(built?);

    run(b, &name, closure, Some(src), Some(dst.clone()), n, None, min);
    Ok((RValue::Use(dst), arr_ty, Repr::F64))
}

/// The body the pool threads run for a `parMap` over counted elements.
///
/// `kernel`'s shape with the two conversions taken out: the element is a
/// pointer the body is handed and the answer is a pointer stored back, and the
/// counting either side is the reference-counting pass's rather than written
/// here.
fn counted_kernel<'a>(
    b: &mut Builder<'a>,
    name: &str,
    elem: &Ty,
    fname: &str,
) -> R<Body> {
    let arr = Ty::Array(Box::new(elem.clone()));
    b.body = Body::new(name.to_string(), (Ty::Void, Repr::Int));
    b.vars.clear();
    let clo = b.body.new_local(Ty::Undef, Repr::F64, Some("closure".into()));
    let src = b.body.new_local(arr.clone(), Repr::F64, Some("src".into()));
    let dst = b.body.new_local(arr, Repr::F64, Some("dst".into()));
    let from = b.body.new_local(Ty::Num, Repr::Int, Some("from".into()));
    let to = b.body.new_local(Ty::Num, Repr::Int, Some("to".into()));
    let slot = b.body.new_local(Ty::Num, Repr::Int, Some("slot".into()));
    let base = b.body.new_local(Ty::Num, Repr::Int, Some("base".into()));
    b.body.params = vec![clo, src, dst, from, to, slot, base];

    let entry = b.fresh();
    b.reachable.clear();
    b.start_entry(entry);
    let handler = pad(b);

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
    let x = b.into_temp(
        RValue::Load(Place::Index {
            base: src,
            index: Box::new(Operand::Copy(Place::Local(i))),
        }),
        elem.clone(),
        Repr::F64,
    );
    let rv = b.call_with(
        Callee::Lambda {
            func: fname.to_string(),
            closure: Operand::Copy(Place::Local(clo)),
        },
        vec![x],
        elem.clone(),
        Repr::F64,
    );
    let y = b.into_temp(rv, elem.clone(), Repr::F64);
    b.emit(StmtKind::Assign(
        Place::Index { base: dst, index: Box::new(Operand::Copy(Place::Local(i))) },
        RValue::Use(y),
    ));
    let next = b.into_temp(
        RValue::Binary(BinOp::Add, Operand::Copy(Place::Local(i)), Operand::Const(Const::Int(1))),
        Ty::Num,
        Repr::Int,
    );
    b.emit(StmtKind::Assign(Place::Local(i), RValue::Use(next)));
    b.terminate(Term::Goto(head));

    b.start(exit);
    let _ = base;
    b.terminate(Term::Return(None));
    caught(b, handler);
    Ok(std::mem::replace(&mut b.body, Body::new(String::new(), (Ty::Void, Repr::Int))))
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

    let min = split_min(b, &cx, 3)?;
    run(b, &name, closure, None, None, n, Some(from), min);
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

    let min = split_min(b, &cx, 3)?;
    run(b, &name, closure.clone(), Some(src), Some(parts), n, None, min);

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

/// One of the seven built-in folds: partials seeded with the identity, one
/// slice each, and the same step again over them here.
///
/// The same shape `parReduce` has, with two differences. The step is this
/// compiler's rather than a lambda, so the kernel is arithmetic with no call
/// per element; and `parAny` and `parAll` stop as soon as their answer is
/// settled, which they may because a boolean does not say which slice settled
/// it.
fn build_fold<'a>(
    b: &mut Builder<'a>,
    cx: Cx<'a>,
    f: Fold,
    fname: Option<&str>,
    closure: Operand,
) -> R<(RValue, Ty, Repr)> {
    let what = cx.name();
    let Some(src_e) = cx.call.arguments.first().and_then(|a| a.as_expression()) else {
        return err(b.file, cx.span, format!("`{what}` needs an array"));
    };
    let (srv, sty, sr) = b.expr(src_e)?;
    let prim = width_of(b, &sty, src_e.span(), what)?;
    let src = b.materialise(srv, sty, sr);
    let n = b.into_temp(RValue::Len(src.clone()), Ty::Num, Repr::Int);

    let (parts, parts_l, wi) = partials(b, cx.span, f.identity(), what)?;
    let name = kernel_name(b);
    let saved = b.swap_out();
    let built = fold_kernel(b, &name, f, prim, fname);
    b.swap_in(saved);
    b.extra.push(built?);
    run(
        b,
        &name,
        closure,
        Some(src),
        Some(parts),
        n,
        None,
        Operand::Const(Const::F64(0f64.to_bits())),
    );

    // The partials, folded here with the same step. `W` is small and this is
    // the one place the answer stops being per slice.
    let acc = b.temp(Ty::Num, Repr::F64);
    let seed = Operand::Const(Const::F64(f.identity().to_bits()));
    b.emit(StmtKind::Assign(Place::Local(acc), RValue::Use(seed)));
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
    let step = combine(b, f, Operand::Copy(Place::Local(acc)), e);
    b.emit(StmtKind::Assign(Place::Local(acc), RValue::Use(step)));
    let next = b.into_temp(
        RValue::Binary(BinOp::Add, Operand::Copy(Place::Local(i)), Operand::Const(Const::Int(1))),
        Ty::Num,
        Repr::Int,
    );
    b.emit(StmtKind::Assign(Place::Local(i), RValue::Use(next)));
    b.terminate(Term::Goto(head));
    b.start(exit);
    let out = Operand::Copy(Place::Local(acc));
    if f.is_bool() {
        // The partials are one and zero, and the answer is whether the fold
        // landed on one. A comparison rather than a truncation, an `i1` being
        // what a `boolean` is here.
        let rv = RValue::Binary(BinOp::Ne, out, Operand::Const(Const::F64(0f64.to_bits())));
        return Ok((rv, Ty::Bool, Repr::Int));
    }
    Ok((RValue::Use(out), Ty::Num, Repr::F64))
}

/// One partial per slice, seeded with the identity, and how many there are.
///
/// A slice that never runs leaves its seed, and folding an identity in changes
/// nothing, which is the whole of why every fold here has one.
fn partials<'a>(
    b: &mut Builder<'a>,
    span: Span,
    seed: f64,
    what: &str,
) -> R<(Operand, crate::mir::LocalId, Operand)> {
    let w = b.rt_call("ts_par_width", vec![], Ty::Num, Repr::F64);
    let w = b.materialise(w, Ty::Num, Repr::F64);
    let wi = b.to_int(w);
    let ty = Ty::TypedArray(crate::ty::Prim::F64);
    let arr = b.rt_call(
        "ts_array_new",
        vec![
            Operand::Const(Const::Int(crate::ty::Prim::F64.size())),
            wi.clone(),
            Operand::Const(Const::AnyOps(Ty::Num)),
        ],
        ty.clone(),
        Repr::F64,
    );
    let arr = b.materialise(arr, ty, Repr::F64);
    let Some(l) = arr.local() else {
        return err(b.file, span, format!("`{what}`'s partials need a local"));
    };
    fill(b, l, wi.clone(), Operand::Const(Const::F64(seed.to_bits())));
    Ok((arr, l, wi))
}

/// The step, over two values already in doubles.
fn combine<'a>(b: &mut Builder<'a>, f: Fold, a: Operand, x: Operand) -> Operand {
    match f {
        Fold::Sum | Fold::Count => {
            b.into_temp(RValue::Binary(BinOp::Add, a, x), Ty::Num, Repr::F64)
        }
        // A NaN wins, which is `Math.min`'s answer and is not what a bare
        // `a < x ? a : x` gives: every comparison with a NaN is false, so that
        // one answers whichever side the NaN is not on. One `x !== x` per
        // element buys the agreement, and it folds into the comparison beside
        // it.
        Fold::Min => nan_first(b, BinOp::Lt, a, x),
        Fold::Max => nan_first(b, BinOp::Gt, a, x),
        // One is true and zero is false, so the maximum is `or` and the
        // minimum is `and`. Neither can see a NaN, the values being this
        // compiler's rather than the program's.
        Fold::Any => pick(b, BinOp::Gt, a, x),
        Fold::All => pick(b, BinOp::Lt, a, x),
        // The lower of two indices, where -1 means that half found nothing.
        // Both sides have to be tested for it: taking the minimum alone let a
        // half with nothing in it beat a half with a hit, so a run whose only
        // match was at 98 answered 9998, which is where the *last* slice found
        // one.
        Fold::FindIndex => {
            let zero = Operand::Const(Const::F64(0f64.to_bits()));
            let a_none = b.into_temp(
                RValue::Binary(BinOp::Lt, a.clone(), zero.clone()),
                Ty::Bool,
                Repr::Int,
            );
            let x_none =
                b.into_temp(RValue::Binary(BinOp::Lt, x.clone(), zero), Ty::Bool, Repr::Int);
            let lower = pick(b, BinOp::Lt, a.clone(), x.clone());
            let keep_a = choose(b, x_none, a, lower);
            choose(b, a_none, x, keep_a)
        }
    }
}

/// `op(a, x) ? a : x`.
fn pick<'a>(b: &mut Builder<'a>, op: BinOp, a: Operand, x: Operand) -> Operand {
    let c = b.into_temp(RValue::Binary(op, a.clone(), x.clone()), Ty::Bool, Repr::Int);
    choose(b, c, a, x)
}

/// The same, with a NaN on either side winning.
///
/// Both sides, and testing only the incoming one was not enough: the
/// accumulator is where a NaN lands, and the next element then compared
/// against it, found every comparison false and took itself. A NaN five
/// thousand elements in came back as the ordinary minimum.
fn nan_first<'a>(b: &mut Builder<'a>, op: BinOp, a: Operand, x: Operand) -> Operand {
    let unordered = |b: &mut Builder<'a>, v: &Operand| {
        b.into_temp(RValue::Binary(BinOp::Ne, v.clone(), v.clone()), Ty::Bool, Repr::Int)
    };
    let a_nan = unordered(b, &a);
    let x_nan = unordered(b, &x);
    let bad = b.into_temp(RValue::Binary(BinOp::BitOr, a_nan, x_nan), Ty::Bool, Repr::Int);
    let ordinary = pick(b, op, a, x);
    choose(b, bad, Operand::Const(Const::F64(f64::NAN.to_bits())), ordinary)
}

/// `cond ? then : else`, as a diamond. The MIR has no conditional value, and
/// LLVM turns this shape back into a `select` before it reaches a branch.
fn choose<'a>(b: &mut Builder<'a>, cond: Operand, then: Operand, other: Operand) -> Operand {
    let out = b.temp(Ty::Num, Repr::F64);
    let yes = b.fresh();
    let no = b.fresh();
    let join = b.fresh();
    b.terminate(Term::If { cond, then: yes, else_: no });
    b.start(yes);
    b.emit(StmtKind::Assign(Place::Local(out), RValue::Use(then)));
    b.terminate(Term::Goto(join));
    b.start(no);
    b.emit(StmtKind::Assign(Place::Local(out), RValue::Use(other)));
    b.terminate(Term::Goto(join));
    b.start(join);
    Operand::Copy(Place::Local(out))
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

/// The block a kernel or a thunk calls the lifted body under.
///
/// An exception raised on a pool thread has no handler above it and would
/// leave the thread rather than the call, which is why a body that could throw
/// was refused. This is the handler. It is made before the call that names it
/// and filled in by [`caught`] after, because a block nothing reaches is one
/// the builder writes nothing into.
fn pad<'a>(b: &mut Builder<'a>) -> BlockId {
    let pad = b.fresh();
    b.body.blocks[pad as usize].catches = true;
    b.unwind.push(pad);
    pad
}

/// `ts_par_caught` and a return, which is the whole of the handler.
///
/// The error stops on this thread and the slice ends; `ts_par_run`,
/// `ts_par_join` and `ts_par_scope_close` raise it again on the thread that
/// started the call, once every slice is in. A slice that ends early leaves
/// its output half written, which nothing reads: the call it belongs to throws
/// rather than answers.
fn caught<'a>(b: &mut Builder<'a>, pad: BlockId) {
    b.unwind.pop();
    b.start(pad);
    let rv = b.rt_call("ts_par_caught", vec![], Ty::Void, Repr::Int);
    b.emit(StmtKind::Eval(rv));
    b.terminate(Term::Return(None));
}

/// `{ minLen }`, read at the call the way `configure`'s options are.
///
/// The smallest slice worth making, which is what the pool's own `TS_PAR_MIN`
/// is a default for: a body costing a microsecond an element wants a smaller
/// one and a body costing a nanosecond wants a larger. Zero means the default.
///
/// `maxLen` is rayon's other half and is refused by name. The split here is
/// static, so a slice is `n / width` and the width is the pool's: there is
/// nothing left to bound it above, and an option that quietly did nothing
/// would be worse than one that says so.
fn split_min<'a>(
    b: &mut Builder<'a>,
    cx: &Cx<'a>,
    at: usize,
) -> R<Operand> {
    let zero = Operand::Const(Const::F64(0f64.to_bits()));
    let Some(opts) = cx.call.arguments.get(at).and_then(|a| a.as_expression()) else {
        return Ok(zero);
    };
    if let Expression::ObjectExpression(o) = opts.without_parentheses() {
        for prop in &o.properties {
            let ObjectPropertyKind::ObjectProperty(prop) = prop else {
                return err(b.file, cx.span, format!("`{}` takes no spread", cx.name()));
            };
            match prop.key.static_name().as_deref() {
                Some("minLen") => {}
                Some("maxLen") => {
                    return err(
                        b.file,
                        prop.span,
                        format!(
                            "`{}` has no `maxLen`: the split is static, so a slice is the \
                             range divided by the pool's width and there is nothing to \
                             bound it above. `minLen` is the half that means something here",
                            cx.name()
                        ),
                    )
                }
                Some(n) => {
                    return err(
                        b.file,
                        prop.span,
                        format!("`{}` has no `{n}` option; it takes minLen", cx.name()),
                    )
                }
                None => return err(b.file, cx.span, format!("`{}` takes a plain name", cx.name())),
            }
        }
    }
    Ok(b.option_as(Some(opts), "minLen", &Ty::Num, Repr::F64, cx.span)?.unwrap_or(zero))
}

fn run<'a>(
    b: &mut Builder<'a>,
    name: &str,
    closure: Operand,
    src: Option<Operand>,
    dst: Option<Operand>,
    n: Operand,
    base: Option<Operand>,
    min: Operand,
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
        vec![
            Operand::Const(Const::FnRef(name.to_string())),
            closure,
            src,
            dst,
            count,
            base,
            min,
        ],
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
            // A fold has `fold_kernel` of its own; this one never sees one.
            Kind::For | Kind::Fold(_) => Ty::Undef,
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
    let handler = pad(b);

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
    // Through `call_with` rather than as an rvalue, which is what gives the
    // call its unwind edge to the pad above.
    let call_lam = |b: &mut Builder<'a>, args: Vec<Operand>, ty: Ty, repr: Repr| -> RValue {
        b.call_with(
            Callee::Lambda {
                func: fname.to_string(),
                closure: Operand::Copy(Place::Local(clo)),
            },
            args,
            ty,
            repr,
        )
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
            let rv = call_lam(b, vec![x], Ty::Num, Repr::F64);
            let y = b.into_temp(rv, Ty::Num, Repr::F64);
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
            // Nothing reads what the body answers, and asking for one where it
            // declared `void` would be a load from a slot the call never wrote.
            call_lam(b, vec![x], Ty::Void, Repr::Int);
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
            let rv = call_lam(b, vec![Operand::Copy(Place::Local(acc)), x], Ty::Num, Repr::F64);
            let y = b.into_temp(rv, Ty::Num, Repr::F64);
            b.emit(StmtKind::Assign(Place::Local(acc), RValue::Use(y)));
        }
        Kind::Fold(_) => unreachable!("a fold has `fold_kernel` of its own"),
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
    caught(b, handler);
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
    let handler = pad(b);
    let callee = Callee::Lambda {
        func: fname.to_string(),
        closure: Operand::Copy(Place::Local(clo)),
    };
    if matches!(ret, Ty::Void | Ty::Never) {
        b.call_with(callee, Vec::new(), Ty::Void, Repr::Int);
    } else {
        // Through a one-element `Float64Array`, which is a pointer and a
        // payload and needs no layout the runtime has to be told: what crosses
        // is a `double`, and every answer a body may give is one until a
        // counted value can be held by two threads.
        let rv = b.call_with(callee, Vec::new(), Ty::Num, Repr::F64);
        let v = b.into_temp(rv, Ty::Num, Repr::F64);
        b.emit(StmtKind::Assign(
            Place::Index { base: out, index: Box::new(Operand::Const(Const::Int(0))) },
            RValue::Use(v),
        ));
    }
    b.terminate(Term::Return(None));
    // A body that threw wrote nothing into `out`, which is what makes the
    // slot's contents irrelevant: the `join` or the `scope` around it raises
    // rather than answering the pair.
    caught(b, handler);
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
    let shared = share_globals(b, &fname);
    b.par_bodies.push(ParBody {
        root: fname.clone(),
        file: b.file,
        span: cb_e.span(),
        what,
        shared,
    });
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

/// `parSort(xs)`, in place and numeric.
///
/// A plain call: there is no body to lift and no closure to hand over, so what
/// the runtime needs is the array and its width. The width is the same tag the
/// sequential `sort` passes, and it is here for the same reason: a payload is
/// uniform bytes and only this side knows what they mean.
pub fn sort<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let Some(src_e) = cx.call.arguments.first().and_then(|a| a.as_expression()) else {
        return err(b.file, cx.span, "`parSort` needs an array");
    };
    let (srv, sty, sr) = b.expr(src_e)?;
    let prim = width_of(b, &sty, src_e.span(), "parSort")?;
    let out_ty = Ty::TypedArray(prim);
    let src = b.materialise(srv, sty, sr);
    let rv = b.rt_call(
        "ts_par_sort",
        vec![src, Operand::Const(Const::F64((prim.tag() as f64).to_bits()))],
        out_ty.clone(),
        Repr::F64,
    );
    Ok((rv, out_ty, Repr::F64))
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

/// The kernel one built-in fold runs on a pool thread.
///
/// `parReduce`'s shape with the step supplied: read this slice's partial out
/// of `dst[slot]`, fold the range into it, and write it back. What each
/// element contributes is the fold's own question, and only the four that take
/// a predicate call anything at all.
fn fold_kernel<'a>(
    b: &mut Builder<'a>,
    name: &str,
    f: Fold,
    prim: crate::ty::Prim,
    fname: Option<&str>,
) -> R<Body> {
    b.body = Body::new(name.to_string(), (Ty::Void, Repr::Int));
    b.vars.clear();
    let clo = b.body.new_local(Ty::Undef, Repr::F64, Some("closure".into()));
    let src = b.body.new_local(Ty::TypedArray(prim), Repr::F64, Some("src".into()));
    let dst = b.body.new_local(
        Ty::TypedArray(crate::ty::Prim::F64),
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
    let handler = pad(b);

    let acc = b.body.new_local(Ty::Num, Repr::F64, Some("acc".into()));
    b.emit(StmtKind::Assign(
        Place::Local(acc),
        RValue::Load(Place::Index {
            base: dst,
            index: Box::new(Operand::Copy(Place::Local(slot))),
        }),
    ));
    let i = b.body.new_local(Ty::Num, Repr::Int, Some("i".into()));
    b.emit(StmtKind::Assign(Place::Local(i), RValue::Use(Operand::Copy(Place::Local(from)))));
    let head = b.fresh();
    let body = b.fresh();
    let exit = b.fresh();
    b.terminate(Term::Goto(head));

    b.start(head);
    let more = b.into_temp(
        RValue::Binary(BinOp::Lt, Operand::Copy(Place::Local(i)), Operand::Copy(Place::Local(to))),
        Ty::Bool,
        Repr::Int,
    );
    // Three of the seven stop the moment this slice's own answer is settled.
    // The test is against the accumulator rather than a flag another thread
    // writes, so no slice waits on any other and the answer is the same either
    // way. See `Fold::keep_going`.
    let cond = match f.keep_going() {
        None => more,
        Some((op, v)) => {
            let open = b.into_temp(
                RValue::Binary(
                    op,
                    Operand::Copy(Place::Local(acc)),
                    Operand::Const(Const::F64(v.to_bits())),
                ),
                Ty::Bool,
                Repr::Int,
            );
            b.into_temp(RValue::Binary(BinOp::BitAnd, more, open), Ty::Bool, Repr::Int)
        }
    };
    b.terminate(Term::If { cond, then: body, else_: exit });

    b.start(body);
    let raw = b.into_temp(
        RValue::Load(Place::Index {
            base: src,
            index: Box::new(Operand::Copy(Place::Local(i))),
        }),
        Ty::Num,
        prim.repr(),
    );
    let x = b.to_f64(raw);
    // What this element contributes. The three arithmetic folds contribute the
    // element; the four with a predicate contribute what the predicate says
    // about it, which for `parFindIndex` is where it is rather than that it is.
    let v = match (f, fname) {
        (Fold::Sum | Fold::Min | Fold::Max, _) => x,
        (_, Some(fname)) => {
            let rv = b.call_with(
                Callee::Lambda {
                    func: fname.to_string(),
                    closure: Operand::Copy(Place::Local(clo)),
                },
                vec![x],
                Ty::Bool,
                Repr::Int,
            );
            let hit = b.into_temp(rv, Ty::Bool, Repr::Int);
            let one = Operand::Const(Const::F64(1f64.to_bits()));
            let zero = Operand::Const(Const::F64(0f64.to_bits()));
            match f {
                Fold::FindIndex => {
                    let here = b.coerce(
                        Operand::Copy(Place::Local(i)),
                        Ty::Num,
                        Repr::Int,
                        Repr::F64,
                    );
                    let none = Operand::Const(Const::F64((-1f64).to_bits()));
                    choose(b, hit, here, none)
                }
                _ => choose(b, hit, one, zero),
            }
        }
        (_, None) => {
            let _ = &base;
            return err(b.file, Span::default(), "a fold with a predicate needs its body");
        }
    };
    let step = combine(b, f, Operand::Copy(Place::Local(acc)), v);
    b.emit(StmtKind::Assign(Place::Local(acc), RValue::Use(step)));
    let next = b.into_temp(
        RValue::Binary(BinOp::Add, Operand::Copy(Place::Local(i)), Operand::Const(Const::Int(1))),
        Ty::Num,
        Repr::Int,
    );
    b.emit(StmtKind::Assign(Place::Local(i), RValue::Use(next)));
    b.terminate(Term::Goto(head));

    b.start(exit);
    b.emit(StmtKind::Assign(
        Place::Index { base: dst, index: Box::new(Operand::Copy(Place::Local(slot))) },
        RValue::Use(Operand::Copy(Place::Local(acc))),
    ));
    b.terminate(Term::Return(None));
    caught(b, handler);
    Ok(std::mem::replace(&mut b.body, Body::new(String::new(), (Ty::Void, Repr::Int))))
}

/// `parFilter(xs, pred)`: the elements the predicate holds at, in order.
///
/// Two passes, because the order is what a program expects and a slice cannot
/// know where its own output begins until every slice before it has counted.
/// The first pass is `parCount` per slice, the caller turns the counts into
/// offsets, and the second pass writes each slice's run at its own offset.
/// rayon's `filter().collect()` is the same two passes for the same reason.
///
/// Nothing is written twice and no two slices write the same element, so the
/// second pass needs no lock and no atomic.
pub fn filter<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let Some(src_e) = cx.call.arguments.first().and_then(|a| a.as_expression()) else {
        return err(b.file, cx.span, "`parFilter` needs an array");
    };
    let Some(cb_e) = cx.call.arguments.get(1).and_then(|a| a.as_expression()) else {
        return err(b.file, cx.span, "`parFilter` needs a predicate");
    };
    let (srv, sty, sr) = b.expr(src_e)?;
    let prim = width_of(b, &sty, src_e.span(), "parFilter")?;
    let src = b.materialise(srv, sty, sr);
    let n = b.into_temp(RValue::Len(src.clone()), Ty::Num, Repr::Int);

    let (fname, lam) = lifted(b, cb_e, "parFilter")?;
    sendable(b, &lam, cb_e.span(), "parFilter")?;
    let (crv, ct, cr) = b.expr(cb_e)?;
    let closure = b.materialise(crv, ct, cr);
    let shared = share_globals(b, &fname);
    b.par_bodies.push(ParBody {
        root: fname.clone(),
        file: b.file,
        span: cb_e.span(),
        what: "parFilter",
        shared,
    });
    if let Some(lifted) = b.extra.iter_mut().find(|x| x.name.trim_start_matches('@') == fname) {
        lifted.env_borrowed = true;
    }

    // Pass one: how many each slice keeps.
    let (counts, counts_l, wi) = partials(b, cx.span, 0.0, "parFilter")?;
    let cname = kernel_name(b);
    let saved = b.swap_out();
    let built = fold_kernel(b, &cname, Fold::Count, prim, Some(&fname));
    b.swap_in(saved);
    b.extra.push(built?);
    // The same minimum in both passes, which is what keeps the offsets the
    // first one wrote true of the second: the width follows the minimum, and
    // two passes that divided the range differently would have slice `k`
    // writing where slice `k-1` did not stop.
    let min = split_min(b, &cx, 2)?;
    run(
        b,
        &cname,
        closure.clone(),
        Some(src.clone()),
        Some(counts.clone()),
        n.clone(),
        None,
        min.clone(),
    );

    // The counts turned into offsets, in place, and the total left over.
    // Serial and over one number per slice, which is a handful of turns.
    let total = b.temp(Ty::Num, Repr::F64);
    let zero = Operand::Const(Const::F64(0f64.to_bits()));
    b.emit(StmtKind::Assign(Place::Local(total), RValue::Use(zero)));
    prefix(b, counts_l, wi, total);

    // Pass two: each slice writes its run at the offset the first pass left in
    // its own slot.
    let out_ty = Ty::TypedArray(prim);
    let kept = b.to_int(Operand::Copy(Place::Local(total)));
    let dst = b.rt_call(
        "ts_array_new",
        vec![
            Operand::Const(Const::Int(prim.size())),
            kept,
            Operand::Const(Const::AnyOps(Ty::Num)),
        ],
        out_ty.clone(),
        Repr::F64,
    );
    let dst = b.materialise(dst, out_ty.clone(), Repr::F64);
    let wname = kernel_name(b);
    let saved = b.swap_out();
    let built = scatter_kernel(b, &wname, prim, &fname);
    b.swap_in(saved);
    b.extra.push(built?);
    // The offsets ride in as the range's base, which is the one argument the
    // second pass needs that the first did not: `src`, `dst` and the slice are
    // already there, and a fourth array would be a fourth allocation for one
    // number a slice.
    run_scatter(b, &wname, closure, src, dst.clone(), counts, n, min);
    Ok((RValue::Use(dst), out_ty, Repr::F64))
}

/// The counts in place, each replaced by the sum of the ones before it, and
/// the whole left in `total`.
fn prefix<'a>(
    b: &mut Builder<'a>,
    arr: crate::mir::LocalId,
    n: Operand,
    total: crate::mir::LocalId,
) {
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
    let here = b.into_temp(
        RValue::Load(Place::Index {
            base: arr,
            index: Box::new(Operand::Copy(Place::Local(i))),
        }),
        Ty::Num,
        Repr::F64,
    );
    b.emit(StmtKind::Assign(
        Place::Index { base: arr, index: Box::new(Operand::Copy(Place::Local(i))) },
        RValue::Use(Operand::Copy(Place::Local(total))),
    ));
    let sum = b.into_temp(
        RValue::Binary(BinOp::Add, Operand::Copy(Place::Local(total)), here),
        Ty::Num,
        Repr::F64,
    );
    b.emit(StmtKind::Assign(Place::Local(total), RValue::Use(sum)));
    let next = b.into_temp(
        RValue::Binary(BinOp::Add, Operand::Copy(Place::Local(i)), Operand::Const(Const::Int(1))),
        Ty::Num,
        Repr::Int,
    );
    b.emit(StmtKind::Assign(Place::Local(i), RValue::Use(next)));
    b.terminate(Term::Goto(head));
    b.start(exit);
}

/// `ts_par_run` with the offsets array where the base would be, which is what
/// `scatter_kernel` reads its own starting point out of.
fn run_scatter<'a>(
    b: &mut Builder<'a>,
    name: &str,
    closure: Operand,
    src: Operand,
    dst: Operand,
    offsets: Operand,
    n: Operand,
    min: Operand,
) {
    let count = b.coerce(n, Ty::Num, Repr::Int, Repr::F64);
    let call = b.rt_call(
        "ts_par_scatter",
        vec![
            Operand::Const(Const::FnRef(name.to_string())),
            closure,
            src,
            dst,
            offsets,
            count,
            min,
        ],
        Ty::Void,
        Repr::Int,
    );
    b.emit(StmtKind::Eval(call));
}

/// The second pass of a `parFilter`: walk this slice, and write each element
/// the predicate holds at into the output at this slice's own running offset.
fn scatter_kernel<'a>(
    b: &mut Builder<'a>,
    name: &str,
    prim: crate::ty::Prim,
    fname: &str,
) -> R<Body> {
    b.body = Body::new(name.to_string(), (Ty::Void, Repr::Int));
    b.vars.clear();
    let clo = b.body.new_local(Ty::Undef, Repr::F64, Some("closure".into()));
    let src = b.body.new_local(Ty::TypedArray(prim), Repr::F64, Some("src".into()));
    let dst = b.body.new_local(Ty::TypedArray(prim), Repr::F64, Some("dst".into()));
    let offs = b.body.new_local(
        Ty::TypedArray(crate::ty::Prim::F64),
        Repr::F64,
        Some("offsets".into()),
    );
    let from = b.body.new_local(Ty::Num, Repr::Int, Some("from".into()));
    let to = b.body.new_local(Ty::Num, Repr::Int, Some("to".into()));
    let slot = b.body.new_local(Ty::Num, Repr::Int, Some("slot".into()));
    b.body.params = vec![clo, src, dst, offs, from, to, slot];

    let entry = b.fresh();
    b.reachable.clear();
    b.start_entry(entry);
    let handler = pad(b);

    let at = b.body.new_local(Ty::Num, Repr::Int, Some("at".into()));
    let start = b.into_temp(
        RValue::Load(Place::Index {
            base: offs,
            index: Box::new(Operand::Copy(Place::Local(slot))),
        }),
        Ty::Num,
        Repr::F64,
    );
    let start = b.to_int(start);
    b.emit(StmtKind::Assign(Place::Local(at), RValue::Use(start)));
    let i = b.body.new_local(Ty::Num, Repr::Int, Some("i".into()));
    b.emit(StmtKind::Assign(Place::Local(i), RValue::Use(Operand::Copy(Place::Local(from)))));
    let head = b.fresh();
    let body = b.fresh();
    let keep = b.fresh();
    let step = b.fresh();
    let exit = b.fresh();
    b.terminate(Term::Goto(head));

    b.start(head);
    let more = b.into_temp(
        RValue::Binary(BinOp::Lt, Operand::Copy(Place::Local(i)), Operand::Copy(Place::Local(to))),
        Ty::Bool,
        Repr::Int,
    );
    b.terminate(Term::If { cond: more, then: body, else_: exit });

    b.start(body);
    let raw = b.into_temp(
        RValue::Load(Place::Index {
            base: src,
            index: Box::new(Operand::Copy(Place::Local(i))),
        }),
        Ty::Num,
        prim.repr(),
    );
    let x = b.to_f64(raw);
    let rv = b.call_with(
        Callee::Lambda {
            func: fname.to_string(),
            closure: Operand::Copy(Place::Local(clo)),
        },
        vec![x.clone()],
        Ty::Bool,
        Repr::Int,
    );
    let hit = b.into_temp(rv, Ty::Bool, Repr::Int);
    b.terminate(Term::If { cond: hit, then: keep, else_: step });

    b.start(keep);
    let stored = b.to_elem(prim, x);
    b.emit(StmtKind::Assign(
        Place::Index { base: dst, index: Box::new(Operand::Copy(Place::Local(at))) },
        RValue::Use(stored),
    ));
    let moved = b.into_temp(
        RValue::Binary(BinOp::Add, Operand::Copy(Place::Local(at)), Operand::Const(Const::Int(1))),
        Ty::Num,
        Repr::Int,
    );
    b.emit(StmtKind::Assign(Place::Local(at), RValue::Use(moved)));
    b.terminate(Term::Goto(step));

    b.start(step);
    let next = b.into_temp(
        RValue::Binary(BinOp::Add, Operand::Copy(Place::Local(i)), Operand::Const(Const::Int(1))),
        Ty::Num,
        Repr::Int,
    );
    b.emit(StmtKind::Assign(Place::Local(i), RValue::Use(next)));
    b.terminate(Term::Goto(head));

    b.start(exit);
    b.terminate(Term::Return(None));
    caught(b, handler);
    Ok(std::mem::replace(&mut b.body, Body::new(String::new(), (Ty::Void, Repr::Int))))
}

/// Every module binding the body reads that the threads may be handed, handed
/// over here and named so the walk allows it.
///
/// At the call and on the calling thread, which is the whole of why this is
/// sound: sharing is one store, nothing else is running yet, and doing it from
/// inside the body would be several slices racing to write the same word.
/// Emitting it every time the call runs costs a load and a branch after the
/// first, `tsi_rc_share` being a no-op on a count that is already shared.
///
/// The body itself and not what it calls. That walk needs the whole program
/// and runs after every body is built, which is too late to emit anything.
fn share_globals<'a>(b: &mut Builder<'a>, fname: &str) -> Vec<String> {
    let Some(body) = b.extra.iter().find(|x| x.name.trim_start_matches('@') == fname) else {
        return Vec::new();
    };
    let mut want: std::collections::BTreeSet<String> = Default::default();
    for blk in &body.blocks {
        for st in &blk.stmts {
            let rv = match &st.kind {
                StmtKind::Assign(_, rv) | StmtKind::Eval(rv) => rv,
                _ => continue,
            };
            for g in read_globals(rv) {
                want.insert(g);
            }
        }
    }
    let mine: Vec<(String, String, Ty, Repr)> = b
        .globals
        .values()
        .filter(|(name, ty, _)| want.contains(name) && shareable(ty))
        .map(|(name, ty, repr)| (name.clone(), name.clone(), ty.clone(), *repr))
        .collect();
    let mut done = Vec::new();
    for (name, _, ty, repr) in mine {
        let helper = match ty.inner() {
            Ty::Str => "ts_share_str",
            _ => "ts_share_array",
        };
        let v = b.into_temp(RValue::Load(Place::Global(name.clone())), ty, repr);
        let call = b.rt_call(helper, vec![v], Ty::Void, Repr::Int);
        b.emit(StmtKind::Eval(call));
        done.push(name);
    }
    done
}

/// What may be handed to the threads: a value whose whole reach this can walk.
///
/// A string has nothing under it. An array's elements are reached through the
/// same `eops->child` the cycle collector's traversal uses, so an array of
/// strings shares its strings and an array of numbers has nothing to share. An
/// array of anything deeper is refused where it is written rather than shared
/// halfway, because what a half-shared value produces is the race this exists
/// to remove.
fn shareable(t: &Ty) -> bool {
    match t.inner() {
        Ty::Str => true,
        Ty::Array(e) => matches!(e.inner(), Ty::Str | Ty::Num | Ty::Bool),
        _ => false,
    }
}
