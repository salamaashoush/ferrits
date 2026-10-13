//! The `fs` members whose arguments decide which behaviour they are.
//!
//! Two kinds. `mkdirSync` and `rmSync` read a flag out of an options object,
//! because it picks between behaviours the runtime already has. The read and
//! write pair are the other kind: node answers a `Buffer` where no encoding
//! was asked for and a string where one was, and takes a string or any typed
//! array to write, so one member is three helpers and which one is a question
//! about what was written rather than about a value.

use super::super::*;
use super::Cx;

/// One argument, or nothing where the call did not write one.
///
/// `visible` is what makes a callback form the same lowering as the promise
/// one underneath it: the trailing callback is hidden, so `readdir(p, opts,
/// cb)` reads its options where `readdir(p, opts)` does and the lowering
/// cannot tell the two calls apart.
fn arg_at<'a>(cx: &Cx<'a>, i: usize) -> Option<&'a Expression<'a>> {
    if cx.visible.is_some_and(|n| i >= n) {
        return None;
    }
    cx.call.arguments.get(i).and_then(|a| a.as_expression())
}

/// The path every one of these starts with.
fn path_of<'a>(b: &mut Builder<'a>, cx: &Cx<'a>, what: &str) -> R<Operand> {
    let Some(e) = arg_at(cx, 0) else {
        return err(b.file, cx.span, format!("`{what}` needs a path"));
    };
    let (rv, t, r) = b.expr_as(e, &Ty::Str, Repr::F64)?;
    Ok(b.materialise(rv, t, r))
}

/// Whether an expression is a string rather than bytes, which is the whole of
/// what decides between the two helpers behind a write.
fn is_string(b: &Builder<'_>, e: &Expression<'_>) -> bool {
    matches!(b.node_ty(e.node_id()).inner(), Ty::Str | Ty::StrLit(_) | Ty::StrSet(_))
}

/// The encoding written at the call, as node spells it: the string itself, or
/// the `encoding` of an options object. `None` means bytes.
///
/// It has to be **written out**, and that is not a limitation this could lift:
/// the encoding decides whether the call answers a string or a `Buffer`, so a
/// variable there is a result type that is not known until the program runs.
/// TypeScript's own declarations say the same thing with an overload per
/// literal. `crate::api::fs::read_file_ty` refuses the same thing with the
/// same words, so the two halves agree.
fn encoding_at<'a>(b: &mut Builder<'a>, cx: &Cx<'a>, i: usize) -> R<Option<String>> {
    let Some(e) = arg_at(cx, i) else { return Ok(None) };
    match e.without_parentheses() {
        Expression::StringLiteral(s) => Ok(Some(s.value.to_string())),
        Expression::ObjectExpression(_) => b.literal_str(Some(e), "encoding", cx.span),
        Expression::NullLiteral(_) => Ok(None),
        _ => err(
            b.file,
            cx.span,
            format!(
                "`{}` needs its encoding written out at the call, as `\"utf8\"` or \
                 `{{ encoding: \"utf8\" }}`: it decides whether this answers a string \
                 or a Buffer, which is not a question a value can answer",
                cx.name()
            ),
        ),
    }
}

/// Whether an encoding is UTF-8, which is the one a `TsString` already holds
/// and so the one with a helper that needs no conversion at either end.
fn is_utf8(enc: &str) -> bool {
    matches!(enc, "utf8" | "utf-8" | "UTF8" | "UTF-8")
}

/// `readFileSync(path)`, `readFileSync(path, "utf8")` and the options-object
/// spelling of the second.
///
/// Three helpers because there are three answers, and picking between them
/// here rather than in the runtime is what keeps the common two free of any
/// conversion: bytes are read into the array's own payload, and UTF-8 is
/// measured and validated by the pass that reads it.
pub fn read_file<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let path = path_of(b, &cx, cx.name())?;
    let enc = encoding_at(b, &cx, 1)?;
    match enc {
        None => {
            let out = Ty::TypedArray(crate::ty::Prim::U8B);
            let rv = b.rt_call("ts_read_file_bytes", vec![path], out.clone(), Repr::F64);
            Ok((rv, out, Repr::F64))
        }
        Some(e) if is_utf8(&e) => {
            let rv = b.rt_call("ts_read_file", vec![path], Ty::Str, Repr::F64);
            Ok((rv, Ty::Str, Repr::F64))
        }
        Some(e) => {
            let name = Operand::Const(Const::Str(b.intern(&e)));
            let rv = b.rt_call("ts_read_file_enc", vec![path, name], Ty::Str, Repr::F64);
            Ok((rv, Ty::Str, Repr::F64))
        }
    }
}

/// `writeFileSync` and `appendFileSync`, which differ by one flag.
pub fn write_file<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    write_or_append(b, cx, false)
}

pub fn append_file<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    write_or_append(b, cx, true)
}

fn write_or_append<'a>(
    b: &mut Builder<'a>,
    cx: Cx<'a>,
    append: bool,
) -> R<(RValue, Ty, Repr)> {
    let path = path_of(b, &cx, cx.name())?;
    let Some(data) = arg_at(&cx, 1) else {
        return err(b.file, cx.span, format!("`{}` needs something to write", cx.name()));
    };
    let flag = Operand::Const(Const::Bool(append));
    if !is_string(b, data) {
        // Bytes, whatever the encoding argument says: node ignores it for a
        // typed array, because there is nothing to encode.
        let (rv, t, r) = b.expr_as(data, &Ty::TypedArray(crate::ty::Prim::U8), Repr::F64)?;
        let bytes = b.materialise(rv, t, r);
        let rv =
            b.rt_call("ts_write_file_bytes", vec![path, bytes, flag], Ty::Void, Repr::Int);
        return Ok((rv, Ty::Void, Repr::Int));
    }
    let (rv, t, r) = b.expr_as(data, &Ty::Str, Repr::F64)?;
    let text = b.materialise(rv, t, r);
    match encoding_at(b, &cx, 2)? {
        None => {
            let rv = b.rt_call("ts_write_file", vec![path, text, flag], Ty::Void, Repr::Int);
            Ok((rv, Ty::Void, Repr::Int))
        }
        Some(e) if is_utf8(&e) => {
            let rv = b.rt_call("ts_write_file", vec![path, text, flag], Ty::Void, Repr::Int);
            Ok((rv, Ty::Void, Repr::Int))
        }
        Some(e) => {
            let name = Operand::Const(Const::Str(b.intern(&e)));
            let rv = b.rt_call(
                "ts_write_file_enc",
                vec![path, text, name, flag],
                Ty::Void,
                Repr::Int,
            );
            Ok((rv, Ty::Void, Repr::Int))
        }
    }
}

/// `mkdirSync(path, { recursive })`.
///
/// The flag is read at the call rather than passed as a value, because it
/// picks between two behaviours the runtime has: without it node reports
/// `EEXIST` for a path that is already there, and with it every missing parent
/// is made. This used to pass `true` unconditionally, so the first behaviour
/// was unreachable.
pub fn mkdir<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let Some(pe) = arg_at(&cx, 0) else {
        return err(b.file, cx.span, "`mkdirSync` needs a path");
    };
    let (rv, t, r) = b.expr_as(pe, &Ty::Str, Repr::F64)?;
    let path = b.materialise(rv, t, r);
    let opts = arg_at(&cx, 1);
    let recursive = b.literal_flag(opts, "recursive", cx.span)?;
    // `0o777` where nothing said, which is node's own default and is a default
    // rather than the mode: `mkdir` puts it through the umask either way, so it
    // is `0o755` on a usual login.
    let mode = b
        .option_num(opts, "mode", cx.span)?
        .unwrap_or(Operand::Const(Const::F64(511f64.to_bits())));
    let rv = b.rt_call(
        "ts_mkdir",
        vec![path, Operand::Const(Const::Bool(recursive)), mode],
        Ty::Void,
        Repr::Int,
    );
    Ok((rv, Ty::Void, Repr::Int))
}

/// `readdirSync(path, { recursive })`.
///
/// The flag is read at the call for the same reason `mkdirSync`'s is: it picks
/// between two walks the runtime has, one reading a directory and one reading
/// a tree, rather than being an argument either of them takes.
pub fn readdir<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let path = path_of(b, &cx, cx.name())?;
    let opts = arg_at(&cx, 1);
    let recursive = b.literal_flag(opts, "recursive", cx.span)?;
    let typed = b.literal_flag(opts, "withFileTypes", cx.span)?;
    let out = cx.ty.clone();
    let rv = b.rt_call(
        if typed { "ts_readdir_types" } else { "ts_readdir" },
        vec![path, Operand::Const(Const::Bool(recursive))],
        out.clone(),
        Repr::F64,
    );
    Ok((rv, out, Repr::F64))
}

/// The options a `stat` was written with, at argument `i`, held to what the
/// rule beside the member read them as.
///
/// `bigint` never reaches the runtime: a `Stats` and a `BigIntStats` are one
/// object, and which of them the call answers is `cx.ty` already. What is
/// left to do here is refuse the spellings the rule could not see through, a
/// spread or a computed key that may carry the flag and a `bigint` that is
/// not a literal, since each of those is a `Stats` here and whatever the value
/// says in node.
fn stat_options<'a>(
    b: &mut Builder<'a>,
    cx: &Cx<'a>,
    i: usize,
    known: &[&str],
) -> R<Option<&'a Expression<'a>>> {
    let Some(opts) = arg_at(cx, i) else { return Ok(None) };
    b.reject_unknown_options(opts, known, cx.name(), cx.span)?;
    b.literal_flag(Some(opts), "bigint", cx.span)?;
    Ok(Some(opts))
}

/// `statSync(path, { bigint, throwIfNoEntry })` and its `lstat` twin.
pub fn stat<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    stat_or_lstat(b, cx, false)
}

pub fn lstat<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    stat_or_lstat(b, cx, true)
}

fn stat_or_lstat<'a>(
    b: &mut Builder<'a>,
    cx: Cx<'a>,
    nofollow: bool,
) -> R<(RValue, Ty, Repr)> {
    let path = path_of(b, &cx, cx.name())?;
    let opts = stat_options(b, &cx, 1, &["bigint", "throwIfNoEntry"])?;
    // `true` unless the call said otherwise, which is node's default: a path
    // that is not there is an error unless something asked for a question
    // instead of an answer.
    let throws = b
        .literal_flag_opt(opts, "throwIfNoEntry", cx.span)?
        .unwrap_or(true);
    let out = cx.ty.clone();
    let rv = b.rt_call(
        "ts_stat",
        vec![
            path,
            Operand::Const(Const::Bool(nofollow)),
            Operand::Const(Const::Bool(throws)),
        ],
        out.clone(),
        Repr::F64,
    );
    Ok((rv, out, cx.repr))
}

/// `fstatSync(fd, { bigint })`.
pub fn fstat<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let Some(e) = arg_at(&cx, 0) else {
        return err(b.file, cx.span, "`fstatSync` needs a descriptor");
    };
    let (rv, t, r) = b.expr_as(e, &Ty::Num, Repr::F64)?;
    let fd = b.materialise(rv, t, r);
    stat_options(b, &cx, 1, &["bigint"])?;
    let out = cx.ty.clone();
    let rv = b.rt_call("ts_fstat_sync", vec![fd], out.clone(), Repr::F64);
    Ok((rv, out, cx.repr))
}

/// `stat(path, { bigint })` and `lstat`, promised.
pub fn stat_async<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    stat_or_lstat_async(b, cx, false)
}

pub fn lstat_async<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    stat_or_lstat_async(b, cx, true)
}

fn stat_or_lstat_async<'a>(
    b: &mut Builder<'a>,
    cx: Cx<'a>,
    nofollow: bool,
) -> R<(RValue, Ty, Repr)> {
    let path = path_of(b, &cx, cx.name())?;
    stat_options(b, &cx, 1, &["bigint"])?;
    let out = cx.ty.clone();
    let rv = b.rt_call(
        "ts_stat_async",
        vec![path, Operand::Const(Const::Bool(nofollow))],
        out.clone(),
        Repr::F64,
    );
    Ok((rv, out, Repr::F64))
}

/// `fh.stat({ bigint })`.
pub fn fh_stat<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let h = cx.receiver(b)?;
    stat_options(b, &cx, 0, &["bigint"])?;
    let out = cx.ty.clone();
    let rv = b.rt_call("ts_fh_stat", vec![h], out.clone(), Repr::F64);
    Ok((rv, out, Repr::F64))
}

/// `fstatSync` held as a value, which is the call that wrote no options.
///
/// The same for the two below it. `values` is the member's required
/// parameters and nothing else, so there is no `bigint` for one of these to
/// have been handed.
pub fn fstat_value<'a>(
    b: &mut Builder<'a>,
    values: &[(Operand, Ty, Repr)],
    _: Span,
) -> R<(RValue, Ty, Repr)> {
    let rv = b.rt_call("ts_fstat_sync", vec![values[0].0.clone()], Ty::Stats, Repr::F64);
    Ok((rv, Ty::Stats, Repr::F64))
}

pub fn stat_value<'a>(
    b: &mut Builder<'a>,
    values: &[(Operand, Ty, Repr)],
    _: Span,
) -> R<(RValue, Ty, Repr)> {
    Ok(stat_or_lstat_value(b, values, false))
}

pub fn lstat_value<'a>(
    b: &mut Builder<'a>,
    values: &[(Operand, Ty, Repr)],
    _: Span,
) -> R<(RValue, Ty, Repr)> {
    Ok(stat_or_lstat_value(b, values, true))
}

fn stat_or_lstat_value(
    b: &mut Builder<'_>,
    values: &[(Operand, Ty, Repr)],
    nofollow: bool,
) -> (RValue, Ty, Repr) {
    let out = Ty::Promise(Box::new(Ty::Stats));
    let rv = b.rt_call(
        "ts_stat_async",
        vec![values[0].0.clone(), Operand::Const(Const::Bool(nofollow))],
        out.clone(),
        Repr::F64,
    );
    (rv, out, Repr::F64)
}

/// The keys `globSync` reads. `exclude` is node's own and is a function, which
/// the runtime would have to re-enter TypeScript for from inside a walk.
const GLOB_OPTIONS: &[&str] = &["cwd", "withFileTypes"];

/// `globSync(pattern, { cwd, withFileTypes })`.
pub fn glob<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let Some(pe) = arg_at(&cx, 0) else {
        return err(b.file, cx.span, "`globSync` needs a pattern");
    };
    let (rv, t, r) = b.expr_as(pe, &Ty::Str, Repr::F64)?;
    let pattern = b.materialise(rv, t, r);
    let opts = arg_at(&cx, 1);
    only_options(b, opts, GLOB_OPTIONS, cx.span)?;
    // The empty string is "where the process is", which the runtime reads as
    // `.` rather than being handed a null.
    let cwd = b.literal_string(opts, "cwd", cx.span)?;
    let cwd = match cwd {
        Operand::Const(Const::Undef) => Operand::Const(Const::Str(b.intern("."))),
        other => other,
    };
    let typed = b.literal_flag(opts, "withFileTypes", cx.span)?;
    let out = cx.ty.clone();
    // The array's element operations, which the runtime is handed rather than
    // knowing: what it builds is a list of strings or a list of `Dirent`s and
    // the counting differs.
    let elem = match out.inner() {
        Ty::Array(inner) => (**inner).clone(),
        other => other.clone(),
    };
    let rv = b.rt_call(
        "ts_glob",
        vec![
            pattern,
            cwd,
            Operand::Const(Const::Bool(typed)),
            Operand::Const(Const::ElemOps(elem)),
        ],
        out.clone(),
        Repr::F64,
    );
    Ok((rv, out, Repr::F64))
}

/// The keys `cpSync` reads. An options object naming anything else is refused,
/// because the alternative is an option written and silently dropped: `filter`
/// is a callback the runtime would have to call back into TypeScript for, and
/// `preserveTimestamps` and `dereference` are behaviours this does not have.
const CP_OPTIONS: &[&str] = &["recursive", "force", "errorOnExist"];

/// `cpSync(from, to, { recursive, force, errorOnExist })`.
pub fn cp<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let from = path_of(b, &cx, cx.name())?;
    let Some(te) = arg_at(&cx, 1) else {
        return err(b.file, cx.span, "`cpSync` needs somewhere to copy to");
    };
    let (rv, t, r) = b.expr_as(te, &Ty::Str, Repr::F64)?;
    let to = b.materialise(rv, t, r);
    let opts = arg_at(&cx, 2);
    only_options(b, opts, CP_OPTIONS, cx.span)?;
    let recursive = b.literal_flag(opts, "recursive", cx.span)?;
    // Node overwrites unless told not to, so this one defaults to on.
    let force = b.literal_flag_opt(opts, "force", cx.span)?.unwrap_or(true);
    let exists = b.literal_flag(opts, "errorOnExist", cx.span)?;
    let rv = b.rt_call(
        "ts_cp",
        vec![
            from,
            to,
            Operand::Const(Const::Bool(recursive)),
            Operand::Const(Const::Bool(force)),
            Operand::Const(Const::Bool(exists)),
        ],
        Ty::Void,
        Repr::Int,
    );
    Ok((rv, Ty::Void, Repr::Int))
}

/// The same, promised. `2` is `CP_DIR` in `src/api/fs_promises.rs`: which of
/// node's own errors a directory raises, the syscall having none to give.
pub fn cp_async<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let from = path_of(b, &cx, cx.name())?;
    let Some(te) = arg_at(&cx, 1) else {
        return err(b.file, cx.span, "`cp` needs somewhere to copy to");
    };
    let (rv, t, r) = b.expr_as(te, &Ty::Str, Repr::F64)?;
    let to = b.materialise(rv, t, r);
    let opts = arg_at(&cx, 2);
    only_options(b, opts, CP_OPTIONS, cx.span)?;
    let recursive = b.literal_flag(opts, "recursive", cx.span)?;
    let force = b.literal_flag_opt(opts, "force", cx.span)?.unwrap_or(true);
    let exists = b.literal_flag(opts, "errorOnExist", cx.span)?;
    let out = Ty::Promise(Box::new(Ty::Void));
    let rv = b.rt_call(
        "ts_cp_async",
        vec![
            from,
            to,
            Operand::Const(Const::Int(2)),
            Operand::Const(Const::Bool(recursive)),
            Operand::Const(Const::Bool(force)),
            Operand::Const(Const::Bool(exists)),
        ],
        out.clone(),
        Repr::F64,
    );
    Ok((rv, out, Repr::F64))
}

/// Refuse an option this member does not read, by name.
///
/// An options bag is `Opts`, which is `unknown` to the checker, so nothing
/// above this notices a key that is written and never looked at. Node acts on
/// every one of its own, so accepting and dropping one is a divergence that
/// looks like the program working.
fn only_options<'a>(
    b: &mut Builder<'a>,
    opts: Option<&'a Expression<'a>>,
    known: &[&str],
    span: Span,
) -> R<()> {
    let Some(Expression::ObjectExpression(o)) = opts.map(|e| e.without_parentheses())
    else {
        return Ok(());
    };
    for p in &o.properties {
        let ObjectPropertyKind::ObjectProperty(p) = p else { continue };
        let Some(name) = p.key.static_name() else { continue };
        if !known.contains(&name.as_ref()) {
            return err(
                b.file,
                span,
                format!("`{name}` is not an option this reads; it takes {}", known.join(", ")),
            );
        }
    }
    Ok(())
}

/// `mkdir(path, { recursive, mode })` and `rm(path, { recursive, force })`,
/// promised. The flags are read at the call for the reason the sync half's
/// are: each picks between behaviours the runtime has.
pub fn mkdir_async<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let path = path_of(b, &cx, cx.name())?;
    let opts = arg_at(&cx, 1);
    let recursive = b.literal_flag(opts, "recursive", cx.span)?;
    let mode = b
        .option_num(opts, "mode", cx.span)?
        .unwrap_or(Operand::Const(Const::F64(511f64.to_bits())));
    let out = Ty::Promise(Box::new(Ty::Void));
    let rv = b.rt_call(
        "ts_mkdir_async",
        vec![path, Operand::Const(Const::Bool(recursive)), mode],
        out.clone(),
        Repr::F64,
    );
    Ok((rv, out, Repr::F64))
}

pub fn rm_async<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let path = path_of(b, &cx, cx.name())?;
    let opts = arg_at(&cx, 1);
    let recursive = b.literal_flag(opts, "recursive", cx.span)?;
    let force = b.literal_flag(opts, "force", cx.span)?;
    let out = Ty::Promise(Box::new(Ty::Void));
    // The `1` is `RM_DIR` in `src/api/fs_promises.rs`: which of node's own
    // errors a directory raises, the syscall having none to give.
    let rv = b.rt_call(
        "ts_rm_async",
        vec![
            path,
            Operand::Const(Const::Int(1)),
            Operand::Const(Const::Bool(recursive)),
            Operand::Const(Const::Bool(force)),
        ],
        out.clone(),
        Repr::F64,
    );
    Ok((rv, out, Repr::F64))
}

/// `readdir(path, { recursive, withFileTypes })`, promised.
pub fn readdir_async<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let path = path_of(b, &cx, cx.name())?;
    let opts = arg_at(&cx, 1);
    let recursive = b.literal_flag(opts, "recursive", cx.span)?;
    let typed = b.literal_flag(opts, "withFileTypes", cx.span)?;
    let out = cx.ty.clone();
    let rv = b.rt_call(
        "ts_readdir_async",
        vec![
            path,
            Operand::Const(Const::Bool(recursive)),
            Operand::Const(Const::Bool(typed)),
        ],
        out.clone(),
        Repr::F64,
    );
    Ok((rv, out, Repr::F64))
}

/// `rmSync(path, { recursive, force })`, whose two flags are read at the call
/// for the same reason: each picks between behaviours rather than being
/// carried into one.
pub fn rm<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let Some(pe) = arg_at(&cx, 0) else {
        return err(b.file, cx.span, "`rmSync` needs a path");
    };
    let (rv, t, r) = b.expr_as(pe, &Ty::Str, Repr::F64)?;
    let path = b.materialise(rv, t, r);
    let opts = arg_at(&cx, 1);
    let recursive = b.literal_flag(opts, "recursive", cx.span)?;
    let force = b.literal_flag(opts, "force", cx.span)?;
    let rv = b.rt_call(
        "ts_rm",
        vec![
            path,
            Operand::Const(Const::Bool(recursive)),
            Operand::Const(Const::Bool(force)),
        ],
        Ty::Void,
        Repr::Int,
    );
    Ok((rv, Ty::Void, Repr::Int))
}

// ------------------------------------------------------- the promised half
//
// The same three answers as above, from the same reading of the call, with the
// async helpers behind them. Written out rather than parameterised on the
// helper names: four `&'static str`s threaded through two functions read worse
// than the two functions.

/// `readFile(path)`, `readFile(path, "utf8")` and the options-object spelling.
pub fn read_file_async<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let path = path_of(b, &cx, cx.name())?;
    let (helper, args, inner) = match encoding_at(b, &cx, 1)? {
        None => (
            "ts_read_file_bytes_async",
            vec![path],
            Ty::TypedArray(crate::ty::Prim::U8B),
        ),
        Some(e) if is_utf8(&e) => ("ts_read_file_async", vec![path], Ty::Str),
        Some(e) => {
            let name = Operand::Const(Const::Str(b.intern(&e)));
            ("ts_read_file_enc_async", vec![path, name], Ty::Str)
        }
    };
    let out = Ty::Promise(Box::new(inner));
    let rv = b.rt_call(helper, args, out.clone(), Repr::F64);
    Ok((rv, out, Repr::F64))
}

pub fn write_file_async<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    write_or_append_async(b, cx, false)
}

pub fn append_file_async<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    write_or_append_async(b, cx, true)
}

fn write_or_append_async<'a>(
    b: &mut Builder<'a>,
    cx: Cx<'a>,
    append: bool,
) -> R<(RValue, Ty, Repr)> {
    let path = path_of(b, &cx, cx.name())?;
    let Some(data) = arg_at(&cx, 1) else {
        return err(b.file, cx.span, format!("`{}` needs something to write", cx.name()));
    };
    let flag = Operand::Const(Const::Bool(append));
    let out = Ty::Promise(Box::new(Ty::Void));
    if !is_string(b, data) {
        let (rv, t, r) = b.expr_as(data, &Ty::TypedArray(crate::ty::Prim::U8), Repr::F64)?;
        let bytes = b.materialise(rv, t, r);
        let rv =
            b.rt_call("ts_write_file_bytes_async", vec![path, bytes, flag], out.clone(), Repr::F64);
        return Ok((rv, out, Repr::F64));
    }
    let (rv, t, r) = b.expr_as(data, &Ty::Str, Repr::F64)?;
    let text = b.materialise(rv, t, r);
    // A string in an encoding that is not UTF-8 is that encoding's bytes, and
    // turning it into them is not a syscall, so it happens here and the
    // promise is over the write alone.
    match encoding_at(b, &cx, 2)? {
        Some(e) if !is_utf8(&e) => {
            let name = Operand::Const(Const::Str(b.intern(&e)));
            let bytes =
                b.rt_call("ts_buf_from_str", vec![text, name], Ty::TypedArray(crate::ty::Prim::U8B), Repr::F64);
            let bytes = b.materialise(bytes, Ty::TypedArray(crate::ty::Prim::U8B), Repr::F64);
            let rv = b.rt_call(
                "ts_write_file_bytes_async",
                vec![path, bytes, flag],
                out.clone(),
                Repr::F64,
            );
            Ok((rv, out, Repr::F64))
        }
        _ => {
            let rv =
                b.rt_call("ts_write_file_async", vec![path, text, flag], out.clone(), Repr::F64);
            Ok((rv, out, Repr::F64))
        }
    }
}

// ------------------------------------------------------- from a descriptor
//
// The same three answers again, with the receiver where the path was. A
// `FileHandle` is the path, so every argument index is one to the left.

pub fn fh_read_file<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let recv = cx.receiver(b)?;
    let (helper, args, inner) = match encoding_at(b, &cx, 0)? {
        None => ("ts_fh_read_file_bytes", vec![recv], Ty::TypedArray(crate::ty::Prim::U8B)),
        Some(e) if is_utf8(&e) => ("ts_fh_read_file", vec![recv], Ty::Str),
        Some(e) => {
            let name = Operand::Const(Const::Str(b.intern(&e)));
            ("ts_fh_read_file_enc", vec![recv, name], Ty::Str)
        }
    };
    let out = Ty::Promise(Box::new(inner));
    let rv = b.rt_call(helper, args, out.clone(), Repr::F64);
    Ok((rv, out, Repr::F64))
}

pub fn fh_write_file<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    fh_write_or_append(b, cx, false)
}

pub fn fh_append_file<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    fh_write_or_append(b, cx, true)
}

fn fh_write_or_append<'a>(
    b: &mut Builder<'a>,
    cx: Cx<'a>,
    append: bool,
) -> R<(RValue, Ty, Repr)> {
    let recv = cx.receiver(b)?;
    let Some(data) = arg_at(&cx, 0) else {
        return err(b.file, cx.span, format!("`{}` needs something to write", cx.name()));
    };
    let flag = Operand::Const(Const::Bool(append));
    let out = Ty::Promise(Box::new(Ty::Void));
    if !is_string(b, data) {
        let (rv, t, r) = b.expr_as(data, &Ty::TypedArray(crate::ty::Prim::U8), Repr::F64)?;
        let bytes = b.materialise(rv, t, r);
        let rv = b.rt_call(
            "ts_fh_write_file_bytes",
            vec![recv, bytes, flag],
            out.clone(),
            Repr::F64,
        );
        return Ok((rv, out, Repr::F64));
    }
    let (rv, t, r) = b.expr_as(data, &Ty::Str, Repr::F64)?;
    let text = b.materialise(rv, t, r);
    match encoding_at(b, &cx, 1)? {
        Some(e) if !is_utf8(&e) => {
            let name = Operand::Const(Const::Str(b.intern(&e)));
            let bytes = b.rt_call(
                "ts_buf_from_str",
                vec![text, name],
                Ty::TypedArray(crate::ty::Prim::U8B),
                Repr::F64,
            );
            let bytes = b.materialise(bytes, Ty::TypedArray(crate::ty::Prim::U8B), Repr::F64);
            let rv = b.rt_call(
                "ts_fh_write_file_bytes",
                vec![recv, bytes, flag],
                out.clone(),
                Repr::F64,
            );
            Ok((rv, out, Repr::F64))
        }
        _ => {
            let rv =
                b.rt_call("ts_fh_write_file", vec![recv, text, flag], out.clone(), Repr::F64);
            Ok((rv, out, Repr::F64))
        }
    }
}

/// A `FileHandle`'s positioned four: `read`, `write`, `readv` and `writev`.
///
/// One lowering because the defaults are the same question four times and
/// none of them is a constant. The length is what is left of the buffer past
/// the offset, the position is node's `null` for wherever the descriptor is,
/// and `write` of a string takes its position where `write` of a buffer takes
/// its offset. Each answers a record, so each is handed the counting
/// operations the compiler emitted for the layout it fills.
pub fn fh_moved<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let recv = cx.receiver(b)?;
    // The same pair the table's `Ops` would have passed: a `Promise` is a
    // container here, so the operations are the record's own.
    let mut carried = cx.ty.inner();
    while let Ty::Promise(inner) | Ty::Array(inner) = carried {
        carried = inner.inner();
    }
    let ops = Operand::Const(Const::ElemOps(carried.clone()));
    let Some(data) = arg_at(&cx, 0) else {
        return err(b.file, cx.span, format!("`{}` needs a buffer", cx.name()));
    };
    let vector = matches!(cx.name(), "readv" | "writev");
    if vector {
        let want = Ty::Array(Box::new(Ty::TypedArray(crate::ty::Prim::U8B)));
        let (rv, t, r) = b.expr_as(data, &want, Repr::F64)?;
        let bufs = b.materialise(rv, t, r);
        let at = position_at(b, &cx, 1)?;
        let helper = if cx.name() == "readv" { "ts_fh_readv" } else { "ts_fh_writev" };
        let rv = b.rt_call(helper, vec![recv, bufs, at, ops], cx.ty.clone(), Repr::F64);
        return Ok((rv, cx.ty, Repr::F64));
    }
    // `write(string, position, encoding)`. UTF-8 is node's default and the
    // only spelling here, a `TsString` already holding those bytes; any other
    // would be a re-encode this call has nowhere to put.
    if cx.name() == "write" && is_string(b, data) {
        if arg_at(&cx, 2).is_some() {
            return err(
                b.file,
                cx.span,
                "`write` writes a string as UTF-8 here, which is node's default and the only encoding a `TsString` already holds",
            );
        }
        let (rv, t, r) = b.expr_as(data, &Ty::Str, Repr::F64)?;
        let text = b.materialise(rv, t, r);
        let at = position_at(b, &cx, 1)?;
        let rv =
            b.rt_call("ts_fh_write_text", vec![recv, text, at, ops], cx.ty.clone(), Repr::F64);
        return Ok((rv, cx.ty, Repr::F64));
    }
    let want = Ty::TypedArray(crate::ty::Prim::U8B);
    let (rv, t, r) = b.expr_as(data, &want, Repr::F64)?;
    let buf = b.materialise(rv, t, r);
    let offset = match arg_at(&cx, 1) {
        Some(e) => {
            let (rv, t, r) = b.expr_as(e, &Ty::Num, Repr::F64)?;
            b.materialise(rv, t, r)
        }
        None => Operand::Const(Const::F64(0f64.to_bits())),
    };
    // What is left of the buffer past the offset, which is node's default and
    // is why this is not a constant in the table.
    let length = match arg_at(&cx, 2) {
        Some(e) => {
            let (rv, t, r) = b.expr_as(e, &Ty::Num, Repr::F64)?;
            b.materialise(rv, t, r)
        }
        None => {
            let len = b.into_temp(RValue::Len(buf.clone()), Ty::Num, Repr::Int);
            let len = b.coerce(len, Ty::Num, Repr::Int, Repr::F64);
            b.into_temp(
                RValue::Binary(BinOp::Sub, len, offset.clone()),
                Ty::Num,
                Repr::F64,
            )
        }
    };
    let at = position_at(b, &cx, 3)?;
    let helper = if cx.name() == "read" { "ts_fh_read" } else { "ts_fh_write" };
    let rv = b.rt_call(
        helper,
        vec![recv, buf, offset, length, at, ops],
        cx.ty.clone(),
        Repr::F64,
    );
    Ok((rv, cx.ty, Repr::F64))
}

/// Where in the file, with node's `null` for wherever the descriptor is.
fn position_at<'a>(b: &mut Builder<'a>, cx: &Cx<'a>, i: usize) -> R<Operand> {
    let Some(e) = arg_at(cx, i) else {
        return Ok(Operand::Const(Const::F64((-1f64).to_bits())));
    };
    if matches!(e.without_parentheses(), Expression::NullLiteral(_)) {
        return Ok(Operand::Const(Const::F64((-1f64).to_bits())));
    }
    let (rv, t, r) = b.expr_as(e, &Ty::Num, Repr::F64)?;
    Ok(b.materialise(rv, t, r))
}

/// `opendirSync(path, options)`, whose options are each refused by name.
///
/// `recursive` is a walk rather than a flag: node's answers the tree one entry
/// at a time and the entries carry the directory they were found in, which is
/// a second traversal behind the same handle. `bufferSize` describes how many
/// entries node reads ahead of the caller, and this one reads exactly one.
/// `encoding` decides whether a name comes back as a string or a `Buffer`,
/// which is a result type rather than an option.
pub fn opendir<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let path = path_of(b, &cx, "opendirSync")?;
    no_dir_options(b, &cx, "opendirSync")?;
    let rv = b.rt_call("ts_opendir", vec![path], Ty::Dir, Repr::F64);
    Ok((rv, Ty::Dir, Repr::F64))
}

/// The same, on a pool thread.
pub fn opendir_async<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let path = path_of(b, &cx, "opendir")?;
    no_dir_options(b, &cx, "opendir")?;
    let out = Ty::Promise(Box::new(Ty::Dir));
    let rv = b.rt_call("ts_opendir_async", vec![path], out.clone(), Repr::F64);
    Ok((rv, out, Repr::F64))
}

/// The three node takes, each refused by name and with its own reason.
///
/// Not `reject_unknown_options` with an empty list, which would say "it takes"
/// and then nothing: three options refused for three different reasons is
/// three sentences, and a program author reading one wants the reason rather
/// than the list it is missing from.
fn no_dir_options<'a>(b: &mut Builder<'a>, cx: &Cx<'a>, what: &str) -> R<()> {
    let Some(e) = arg_at(cx, 1) else { return Ok(()) };
    let Expression::ObjectExpression(o) = e.without_parentheses() else {
        return err(b.file, cx.span, format!("`{what}` takes a path and its options"));
    };
    // The first is enough: every one of them is refused, so there is nothing
    // the rest could add but a second sentence about the same call.
    if let Some(p) = o.properties.first() {
        let ObjectPropertyKind::ObjectProperty(prop) = p else {
            return err(b.file, cx.span, format!("`{what}`'s options have to be written out here"));
        };
        let Some(name) = crate::infer::prop_name(&prop.key) else {
            return err(b.file, cx.span, format!("`{what}`'s options have to be written out here"));
        };
        let why = match name.as_str() {
            "recursive" => {
                "a walk rather than a flag: node's answers the whole tree one \
                 entry at a time and each entry carries the directory it was \
                 found in, which is a second traversal behind the same handle"
            }
            "bufferSize" => {
                "how many entries node reads ahead of the caller, and this one \
                 reads exactly the one it was asked for"
            }
            "encoding" => {
                "whether a name comes back as a string or a `Buffer`, which is \
                 a result type rather than an option"
            }
            other => {
                return err(
                    b.file,
                    cx.span,
                    format!("`{what}` has no `{other}` option"),
                )
            }
        };
        return err(b.file, cx.span, format!("`{what}`'s `{name}` is {why}, and is not built"));
    }
    Ok(())
}

/// `createReadStream(path, options)`, whose options are each refused by name.
pub fn create_read_stream<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let path = path_of(b, &cx, "createReadStream")?;
    no_stream_options(b, arg_at(&cx, 1), &cx, "createReadStream")?;
    let out = read_stream_ty();
    let rv = b.rt_call("ts_create_read_stream", vec![path], out.clone(), Repr::F64);
    Ok((rv, out, Repr::F64))
}

/// `createWriteStream(path, options)`, whose options are refused the way
/// `createReadStream`'s are.
pub fn create_write_stream<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let path = path_of(b, &cx, "createWriteStream")?;
    no_stream_options(b, arg_at(&cx, 1), &cx, "createWriteStream")?;
    let out = write_stream_ty();
    let rv = b.rt_call("ts_create_write_stream", vec![path], out.clone(), Repr::F64);
    Ok((rv, out, Repr::F64))
}

/// The same two over a descriptor a `FileHandle` already has.
///
/// The handle's descriptor is **taken**, which is node's own answer: after
/// `fh.createReadStream()` node's `fh.fd` is `-1`, every later operation on it
/// is node's "file closed", a second `createReadStream` is a `RangeError`
/// naming the `-1`, and `fh.close()` resolves having nothing left to close. A
/// `dup(2)` would leave the handle usable and diverge from all four.
pub fn fh_read_stream<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let h = cx.receiver(b)?;
    no_stream_options(b, arg_at(&cx, 0), &cx, "createReadStream")?;
    let out = read_stream_ty();
    let rv = b.rt_call("ts_fh_create_read_stream", vec![h], out.clone(), Repr::F64);
    Ok((rv, out, Repr::F64))
}

pub fn fh_write_stream<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let h = cx.receiver(b)?;
    no_stream_options(b, arg_at(&cx, 0), &cx, "createWriteStream")?;
    let out = write_stream_ty();
    let rv = b.rt_call("ts_fh_create_write_stream", vec![h], out.clone(), Repr::F64);
    Ok((rv, out, Repr::F64))
}

fn read_stream_ty() -> Ty {
    Ty::Readable(Box::new(Ty::TypedArray(crate::ty::Prim::U8B)))
}

fn write_stream_ty() -> Ty {
    Ty::Writable(Box::new(Ty::TypedArray(crate::ty::Prim::U8B)))
}

/// The options node's four stream constructors take, each refused with its own
/// reason.
///
/// Not `reject_unknown_options` with an empty list, for the reason
/// `no_dir_options` gives: nine options refused for six different reasons is
/// six sentences, and a program author reading one wants the reason rather
/// than the list it is missing from.
fn no_stream_options<'a>(
    b: &mut Builder<'a>,
    arg: Option<&'a Expression<'a>>,
    cx: &Cx<'a>,
    what: &str,
) -> R<()> {
    let Some(e) = arg else { return Ok(()) };
    let Expression::ObjectExpression(o) = e.without_parentheses() else {
        return err(b.file, cx.span, format!("`{what}`'s options have to be written out here"));
    };
    // The first is enough: every one of them is refused, so there is nothing
    // the rest could add but a second sentence about the same call.
    let Some(p) = o.properties.first() else { return Ok(()) };
    let ObjectPropertyKind::ObjectProperty(prop) = p else {
        return err(b.file, cx.span, format!("`{what}`'s options have to be written out here"));
    };
    let Some(name) = crate::infer::prop_name(&prop.key) else {
        return err(b.file, cx.span, format!("`{what}`'s options have to be written out here"));
    };
    let why = match name.as_str() {
        "encoding" => {
            "what a chunk is, from a `Buffer` to a string, which is a result \
             type here and not an option"
        }
        "start" | "end" => {
            "a range this reader does not have separately from the file; read \
             the descriptor with `fh.read` where a range is what you want"
        }
        "highWaterMark" => {
            "the mark the stream underneath already sets, and node's is what \
             the chunk boundaries a `data` listener sees are"
        }
        "autoClose" | "emitClose" | "fd" => {
            "a descriptor this stream owns for its own length and no longer, \
             which is not a thing a flag can change here"
        }
        "flags" | "mode" => {
            "how the file is opened, and this one opens it the single way \
             node's does; `fs.open` is where a program chooses"
        }
        "signal" | "fs" => {
            "a cancellation and a file system implementation of the program's \
             own, neither of which the runtime reaches back into"
        }
        other => {
            return err(b.file, cx.span, format!("`{what}` has no `{other}` option"));
        }
    };
    err(b.file, cx.span, format!("`{what}`'s `{name}` is {why}, and is not built"))
}

/// Every callback form in `fs`, which is one lowering and not thirty.
///
/// Node documents these as the ones not to use and `fs/promises` is the same
/// surface, so each of them *is* the promise-shaped call of the same name with
/// a reaction on the end. The promise half is lowered by its own line in
/// `src/api/fs_promises.rs` with the callback hidden, so neither half can come
/// to disagree with the other about what a path or an option means.
///
/// What the callback's second parameter is comes off this member's own
/// declaration rather than from a second table: the line that declares the
/// callback form spells the callback, and the value is what the promise
/// resolves to.
pub fn callback<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let name = cx.name();
    let Some(cb) = cx.call.arguments.last().and_then(|a| a.as_expression()) else {
        return err(b.file, cx.span, format!("`{name}` needs a callback"));
    };
    let visible = cx.call.arguments.len() - 1;
    let declared = (cx.member.params)(&Ty::Void);
    let Some(Ty::Fn(shape)) = declared.last().map(|t| t.inner().clone()) else {
        return err(b.file, cx.span, format!("`{name}`'s last parameter is not a callback"));
    };
    let value = shape.params.get(1).cloned().unwrap_or(Ty::Void);
    let out = Ty::Promise(Box::new(value.clone()));

    let Some(m) = crate::api::find("fs/promises", name) else {
        return err(b.file, cx.span, format!("`fs/promises` has no `{name}` to run"));
    };
    let promise = match m.lower {
        crate::api::Lower::Custom(lower) => {
            let inner = Cx {
                member: m,
                call: cx.call,
                recv: None,
                recv_ty: Ty::Void,
                recv_repr: Repr::F64,
                ty: out.clone(),
                repr: Repr::F64,
                span: cx.span,
                visible: Some(visible),
            };
            let (rv, t, r) = lower(b, inner)?;
            b.materialise(rv, t, r)
        }
        crate::api::Lower::Rt(helper, spec) => {
            let Some(rt) = crate::rt::find(helper) else {
                return err(b.file, cx.span, format!("the runtime has no `{helper}`"));
            };
            let sig = m.sig(&Ty::Void);
            let reprs = crate::api::member_reprs(m, sig.params.len())
                .map_or_else(|| vec![Repr::F64; sig.params.len()], |(a, _)| a);
            let supplied = b.args_upto(cx.call, visible, &sig.params, &reprs)?;
            let args = b.table_args(
                spec,
                &supplied,
                visible,
                None,
                None,
                cx.span,
                ("fs", name),
                &out,
            )?;
            let rv = b.rt_call(rt.name, args, out.clone(), Repr::F64);
            b.materialise(rv, out.clone(), Repr::F64)
        }
        _ => {
            return err(
                b.file,
                cx.span,
                format!("`fs/promises`'s `{name}` is not built, so its callback form is not either"),
            )
        }
    };
    b.callback_reaction(promise, &value, cb, cx.span)?;
    Ok((RValue::Use(Operand::Const(Const::Undef)), Ty::Void, Repr::Int))
}

/// `bigint: true`, refused by name rather than left out of the allowed list.
///
/// Node has it and `watchFile` here does not. It decides what the listener is
/// handed, a `BigIntStats` pair in place of a `Stats` one, and a listener's
/// parameters are the ones the member declares: nothing reads them off an
/// option written beside it.
fn no_bigint_stats<'a>(
    b: &Builder<'a>,
    e: &'a Expression<'a>,
    what: &str,
    span: Span,
) -> R<()> {
    let Expression::ObjectExpression(o) = e.without_parentheses() else { return Ok(()) };
    for p in &o.properties {
        let ObjectPropertyKind::ObjectProperty(p) = p else { continue };
        let Some(name) = p.key.static_name() else { continue };
        if name == "bigint" {
            return err(
                b.file,
                span,
                format!(
                    "`{what}` has no `bigint` option: it decides whether the \
                     listener is handed a `Stats` pair or a `BigIntStats` one, \
                     and a listener's parameters are declared here rather than \
                     read off an option"
                ),
            );
        }
    }
    Ok(())
}

/// The listener both of these take, which is the same pair either way.
fn stats_listener() -> Ty {
    Ty::Fn(Box::new(crate::ty::FnTy::new(vec![Ty::Stats, Ty::Stats], Ty::Void)))
}

/// `fs.watchFile(path[, options], listener)`.
///
/// The options sit between the path and the listener, which is node's shape
/// and the one `crate::api::param_at` exists for. Written out at the call, so
/// the interval reaches the runtime as a number and the two flags as what they
/// are rather than as an object to walk.
pub fn watch_file<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let path = path_of(b, &cx, "watchFile")?;
    let Some(cbe) = cx.call.arguments.last().and_then(|a| a.as_expression()) else {
        return err(b.file, cx.span, "`watchFile` needs a listener");
    };
    let (crv, ct, cr) = b.expr_as(cbe, &stats_listener(), Repr::F64)?;
    let cb = b.materialise(crv, ct, cr);
    let opts = (cx.call.arguments.len() > 2)
        .then(|| arg_at(&cx, 1))
        .flatten();
    if let Some(o) = opts {
        no_bigint_stats(b, o, "watchFile", cx.span)?;
        b.reject_unknown_options(o, &["interval", "persistent"], "watchFile", cx.span)?;
    }
    // Node's own default is 5007 and not 5000, and the prime is the point: two
    // watchers made at the same instant with the default do not settle onto
    // one tick and stat together for ever.
    let interval = b
        .option_num(opts, "interval", cx.span)?
        .unwrap_or(Operand::Const(Const::F64(5007f64.to_bits())));
    let persistent = b
        .option_as(opts, "persistent", &Ty::Bool, Repr::Int, cx.span)?
        .unwrap_or(Operand::Const(Const::Bool(true)));
    let rv = b.rt_call(
        "ts_watch_file",
        vec![path, interval, persistent, cb],
        Ty::StatWatcher,
        Repr::F64,
    );
    Ok((rv, Ty::StatWatcher, Repr::F64))
}

/// `fs.unwatchFile(path[, listener])`, which is the watcher's own `stop` where
/// no listener is named.
pub fn unwatch_file<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let path = path_of(b, &cx, "unwatchFile")?;
    let cb = match arg_at(&cx, 1) {
        Some(e) => {
            let (rv, t, r) = b.expr_as(e, &stats_listener(), Repr::F64)?;
            b.materialise(rv, t, r)
        }
        // The absent listener as the null pointer rather than the `null`
        // value: `Const::Null` is an object the runtime would read as a
        // listener that is there, so `unwatchFile(path)` took nothing off and
        // stopped nothing.
        None => Operand::Const(Const::Undef),
    };
    let call = b.rt_call("ts_unwatch_file", vec![path, cb], Ty::Void, Repr::Int);
    b.emit(StmtKind::Eval(call));
    Ok((RValue::Use(Operand::Const(Const::Undef)), Ty::Void, Repr::Int))
}

/// `ref` and `unref` on the watcher, which answer the receiver as node's do.
pub fn watcher<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let recv = cx.receiver(b)?;
    let helper = if cx.name() == "ref" {
        "ts_statwatcher_ref"
    } else {
        "ts_statwatcher_unref"
    };
    let call = b.rt_call(helper, vec![recv.clone()], Ty::Void, Repr::Int);
    b.emit(StmtKind::Eval(call));
    Ok((RValue::Use(recv), Ty::StatWatcher, cx.repr))
}

/// A time argument as the seconds node reads it: a number as it is, and a
/// `Date` as its milliseconds over a thousand.
fn seconds_at<'a>(b: &mut Builder<'a>, cx: &Cx<'a>, i: usize) -> R<Operand> {
    let Some(e) = cx.call.arguments.get(i).and_then(|a| a.as_expression()) else {
        return err(b.file, cx.span, "a time is missing here");
    };
    if matches!(b.node_ty(e.node_id()).inner(), Ty::Date) {
        let (rv, t, r) = b.expr(e)?;
        let date = b.materialise(rv, t, r);
        let ms = b.rt_call("ts_date_time", vec![date], Ty::Num, Repr::F64);
        let ms = b.materialise(ms, Ty::Num, Repr::F64);
        let s = RValue::Binary(BinOp::Div, ms, Operand::Const(Const::F64(1000f64.to_bits())));
        return Ok(b.materialise(s, Ty::Num, Repr::F64));
    }
    if matches!(b.node_ty(e.node_id()).inner(), Ty::Str | Ty::StrLit(_)) {
        let (rv, t, r) = b.expr(e)?;
        let text = b.materialise(rv, t.clone(), r);
        let (rv, t, r) = b.to_number_op(text, &t, r, Repr::F64, e.span())?;
        return Ok(b.materialise(rv, t, r));
    }
    let (rv, t, r) = b.expr_as(e, &Ty::Num, Repr::F64)?;
    Ok(b.materialise(rv, t, r))
}

fn utimes_args<'a>(b: &mut Builder<'a>, cx: &Cx<'a>, first: &Ty) -> R<Vec<Operand>> {
    let Some(e) = cx.call.arguments.first().and_then(|a| a.as_expression()) else {
        return err(b.file, cx.span, "a path or a descriptor is missing here");
    };
    let (rv, t, r) = b.expr_as(e, first, Repr::F64)?;
    let target = b.materialise(rv, t, r);
    let atime = seconds_at(b, cx, 1)?;
    let mtime = seconds_at(b, cx, 2)?;
    Ok(vec![target, atime, mtime])
}

fn utimes_on<'a>(b: &mut Builder<'a>, cx: Cx<'a>, follow_not: bool) -> R<(RValue, Ty, Repr)> {
    let mut args = utimes_args(b, &cx, &Ty::Str)?;
    args.push(Operand::Const(Const::Bool(follow_not)));
    let call = b.rt_call("ts_utimes", args, Ty::Void, Repr::Int);
    b.emit(StmtKind::Eval(call));
    Ok((RValue::Use(Operand::Const(Const::Undef)), Ty::Void, Repr::Int))
}

pub fn utimes_sync<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    utimes_on(b, cx, false)
}

pub fn lutimes_sync<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    utimes_on(b, cx, true)
}

pub fn futimes_sync<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let args = utimes_args(b, &cx, &Ty::Num)?;
    let call = b.rt_call("ts_futimes_sync", args, Ty::Void, Repr::Int);
    b.emit(StmtKind::Eval(call));
    Ok((RValue::Use(Operand::Const(Const::Undef)), Ty::Void, Repr::Int))
}

fn utimes_promise<'a>(b: &mut Builder<'a>, cx: Cx<'a>, follow_not: bool) -> R<(RValue, Ty, Repr)> {
    let mut args = utimes_args(b, &cx, &Ty::Str)?;
    args.push(Operand::Const(Const::Bool(follow_not)));
    let out = Ty::Promise(Box::new(Ty::Void));
    let rv = b.rt_call("ts_utimes_async", args, out.clone(), Repr::F64);
    Ok((rv, out, Repr::F64))
}

pub fn utimes_async<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    utimes_promise(b, cx, false)
}

pub fn lutimes_async<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    utimes_promise(b, cx, true)
}
