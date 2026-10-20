//! The `fs` members whose arguments decide which behaviour they are.
//!
//! Two kinds. `mkdirSync` and `rmSync` read flags out of an options object,
//! each picking between behaviours the runtime already has. The read and
//! write pair are the other kind: node answers a `Buffer` where no encoding
//! was asked for and a string where one was, and takes a string or any typed
//! array to write, so one member is three helpers and which one is a question
//! about the types of what it was handed.
//!
//! Most of these are written against `Args` and read their options through
//! `build/options.rs`, so the object may be written at the call or held in a
//! value, and the member may be called where a program writes the call, held
//! as a function, or reached through an interface a module stands behind.

use std::sync::Arc;
use super::super::options::{Options, Text};
use super::super::*;
use super::{Args, Cx, Passed};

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

/// The same, for a lowering written against its arguments.
fn path<'a>(b: &mut Builder<'a>, cx: &Args<'a>) -> R<Operand> {
    let Some(p) = cx.at(0) else {
        return err(b.file, cx.span, format!("`{}` needs a path", cx.name()));
    };
    b.passed_as(p, &Ty::Str, Repr::F64)
}

/// Whether an expression is a string rather than bytes, which is the whole of
/// what decides between the two helpers behind a write.
fn is_string(b: &Builder<'_>, e: &Expression<'_>) -> bool {
    matches!(b.node_ty(e.node_id()).inner(), Ty::Str | Ty::StrLit(_) | Ty::StrSet(_))
}

/// What a write was handed, as far as its type says: a string, or bytes.
///
/// A member held as a value takes its data as `unknown`, the table having no
/// spelling for a string or any typed array, and which helper writes it is
/// decided here rather than as the program runs. That one is refused by name.
fn writes_text<'a>(b: &Builder<'a>, cx: &Args<'a>, data: &Passed<'a>) -> R<bool> {
    match b.passed_ty(data).inner() {
        Ty::Str | Ty::StrLit(_) | Ty::StrSet(_) => Ok(true),
        Ty::TypedArray(_) | Ty::ArrayBuffer => Ok(false),
        other => err(
            b.file,
            cx.span,
            format!(
                "`{}` writes a string or a typed array, and which of the two decides the call it makes; \
                 this is a `{}`, so call it where the data's type says which",
                cx.name(),
                b.a.show(other)
            ),
        ),
    }
}

/// How a read or a write spells its text: `None` is bytes on the way in and
/// UTF-8 on the way out, which is node's default for each.
enum Encoding {
    None,
    /// Written out, or the one string its type allows: known while compiling.
    Known(String),
    /// One of node's names, held in a value.
    Runs { name: Operand, always: bool },
}

/// The encoding the options name, as node spells it: the string itself, or
/// the `encoding` of an options object.
fn encoding<'a>(b: &mut Builder<'a>, opts: &Options<'a>) -> R<Encoding> {
    Ok(match b.text(opts, "encoding")? {
        Text::Absent => Encoding::None,
        Text::Known(name) => Encoding::Known(name),
        Text::Runs { value, always } => Encoding::Runs { name: value, always },
    })
}

/// Whether an encoding is UTF-8, which is the one a `TsString` already holds
/// and so the one with a helper that needs no conversion at either end.
fn is_utf8(enc: &str) -> bool {
    matches!(enc, "utf8" | "utf-8" | "UTF8" | "UTF-8")
}

/// The options a read takes besides its encoding, each refused by name: a
/// file is opened for reading the one way here, and nothing cancels a read.
fn read_options<'a>(b: &mut Builder<'a>, cx: &Args<'a>, opts: &Options<'a>) -> R<()> {
    match b.text(opts, "flag")? {
        Text::Absent => {}
        Text::Known(flag) if flag == "r" => {}
        _ => {
            return err(
                b.file,
                cx.span,
                format!("`{}`'s `flag` is not built: a file is opened `\"r\"` to be read here", cx.name()),
            )
        }
    }
    if b.option_named(opts, "signal")? {
        return err(
            b.file,
            cx.span,
            format!("`{}`'s `signal` is not built: nothing here cancels a read that has started", cx.name()),
        );
    }
    Ok(())
}

/// Which helper reads a file, and the encoding it is handed where it takes
/// one: the bytes, the string they are as UTF-8, or as another encoding.
enum Reads {
    Bytes,
    Utf8,
    Encoded(Operand),
}

/// What a read answers is the rule's to say, and the encoding is what the
/// rule read it off: a string wherever one is named, known or not.
fn reads<'a>(b: &mut Builder<'a>, cx: &Args<'a>, at: usize) -> R<Reads> {
    let opts = b.open_or(cx, at, "encoding")?;
    read_options(b, cx, &opts)?;
    match encoding(b, &opts)? {
        Encoding::None => Ok(Reads::Bytes),
        Encoding::Known(e) if is_utf8(&e) => Ok(Reads::Utf8),
        Encoding::Known(e) => Ok(Reads::Encoded(Operand::Const(Const::Str(b.intern(&e))))),
        Encoding::Runs { name, always: true } => Ok(Reads::Encoded(name)),
        Encoding::Runs { always: false, .. } => err(
            b.file,
            cx.span,
            format!(
                "`{}` answers a string or a Buffer by whether it has an encoding, and here that is \
                 decided as the program runs; give the encoding a type that is always one",
                cx.name()
            ),
        ),
    }
}

/// `readFileSync(path)`, `readFileSync(path, "utf8")` and the options-object
/// spelling of the second.
///
/// Three helpers because there are three answers, and picking between them
/// here rather than in the runtime is what keeps the common two free of any
/// conversion: bytes are read into the array's own payload, and UTF-8 is
/// measured and validated by the pass that reads it.
pub fn read_file<'a>(b: &mut Builder<'a>, cx: Args<'a>) -> R<(RValue, Ty, Repr)> {
    let path = path(b, &cx)?;
    match reads(b, &cx, 1)? {
        Reads::Bytes => {
            let out = Ty::TypedArray(crate::ty::Prim::U8B);
            let rv = b.rt_call("ts_read_file_bytes", vec![path], out.clone(), Repr::F64);
            Ok((rv, out, Repr::F64))
        }
        Reads::Utf8 => {
            let rv = b.rt_call("ts_read_file", vec![path], Ty::Str, Repr::F64);
            Ok((rv, Ty::Str, Repr::F64))
        }
        Reads::Encoded(name) => {
            let rv = b.rt_call("ts_read_file_enc", vec![path, name], Ty::Str, Repr::F64);
            Ok((rv, Ty::Str, Repr::F64))
        }
    }
}

/// How a write opens its file where the options say: node's own flag
/// spelling, or the null pointer for the member's default, and the mode a
/// file it creates is given.
struct Opens {
    flag: Operand,
    mode: Operand,
}

/// A write's options besides its encoding. `None` where neither `flag` nor
/// `mode` is among them, which is the write that has always been lowered.
fn opens<'a>(b: &mut Builder<'a>, cx: &Args<'a>, opts: &Options<'a>) -> R<Option<Opens>> {
    for (name, why) in [
        ("flush", "the data is handed to the kernel and nothing here waits for the disk"),
        ("signal", "nothing here cancels a write that has started"),
    ] {
        if b.option_named(opts, name)? {
            return err(b.file, cx.span, format!("`{}`'s `{name}` is not built: {why}", cx.name()));
        }
    }
    if !b.option_named(opts, "flag")? && !b.option_named(opts, "mode")? {
        return Ok(None);
    }
    let flag = match b.text(opts, "flag")? {
        Text::Absent => Operand::Const(Const::Undef),
        Text::Known(flag) => Operand::Const(Const::Str(b.intern(&flag))),
        Text::Runs { value, .. } => value,
    };
    // `0o666` where nothing said, which is node's default and goes through
    // the umask as every mode does.
    let mode = b.option_or(opts, "mode", &Ty::Num, Repr::F64, Operand::Const(Const::F64(438f64.to_bits())))?;
    Ok(Some(Opens { flag, mode }))
}

/// `writeFileSync` and `appendFileSync`, which differ by one flag.
pub fn write_file<'a>(b: &mut Builder<'a>, cx: Args<'a>) -> R<(RValue, Ty, Repr)> {
    write_or_append(b, cx, false)
}

pub fn append_file<'a>(b: &mut Builder<'a>, cx: Args<'a>) -> R<(RValue, Ty, Repr)> {
    write_or_append(b, cx, true)
}

/// A string as the bytes a named encoding spells it in.
fn encoded<'a>(b: &mut Builder<'a>, text: Operand, name: Operand) -> Operand {
    let bytes = Ty::TypedArray(crate::ty::Prim::U8B);
    let rv = b.rt_call("ts_buf_from_str", vec![text, name], bytes.clone(), Repr::F64);
    b.materialise(rv, bytes, Repr::F64)
}

fn write_or_append<'a>(
    b: &mut Builder<'a>,
    cx: Args<'a>,
    append: bool,
) -> R<(RValue, Ty, Repr)> {
    let path = path(b, &cx)?;
    let Some(data) = cx.at(1) else {
        return err(b.file, cx.span, format!("`{}` needs something to write", cx.name()));
    };
    let flag = Operand::Const(Const::Bool(append));
    let done = |rv| Ok((rv, Ty::Void, Repr::Int));
    if !writes_text(b, &cx, data)? {
        // Bytes, whatever the encoding argument says: node ignores it for a
        // typed array, because there is nothing to encode.
        let bytes = b.passed_as(data, &Ty::TypedArray(crate::ty::Prim::U8), Repr::F64)?;
        let opts = b.open_or(&cx, 2, "encoding")?;
        return match opens(b, &cx, &opts)? {
            None => done(b.rt_call("ts_write_file_bytes", vec![path, bytes, flag], Ty::Void, Repr::Int)),
            Some(Opens { flag: how, mode }) => done(b.rt_call(
                "ts_write_file_bytes_as",
                vec![path, bytes, how, mode, flag],
                Ty::Void,
                Repr::Int,
            )),
        };
    }
    let text = b.passed_as(data, &Ty::Str, Repr::F64)?;
    let opts = b.open_or(&cx, 2, "encoding")?;
    let name = match encoding(b, &opts)? {
        Encoding::None => None,
        Encoding::Known(e) if is_utf8(&e) => None,
        Encoding::Known(e) => Some(Operand::Const(Const::Str(b.intern(&e)))),
        Encoding::Runs { name, .. } => Some(name),
    };
    match (opens(b, &cx, &opts)?, name) {
        (None, None) => done(b.rt_call("ts_write_file", vec![path, text, flag], Ty::Void, Repr::Int)),
        (None, Some(name)) => {
            done(b.rt_call("ts_write_file_enc", vec![path, text, name, flag], Ty::Void, Repr::Int))
        }
        (Some(Opens { flag: how, mode }), None) => {
            done(b.rt_call("ts_write_file_as", vec![path, text, how, mode, flag], Ty::Void, Repr::Int))
        }
        (Some(Opens { flag: how, mode }), Some(name)) => {
            let bytes = encoded(b, text, name);
            done(b.rt_call("ts_write_file_bytes_as", vec![path, bytes, how, mode, flag], Ty::Void, Repr::Int))
        }
    }
}

/// Whether a `mkdir` answers the first directory it made, which is what the
/// rule beside the member decided from `recursive`: node answers a path
/// where the option is on and nothing where it is not.
fn answers_made(ty: &Ty) -> bool {
    let held = match ty.inner() {
        Ty::Promise(inner) => inner.inner(),
        other => other,
    };
    matches!(held, Ty::Str)
}

/// `mkdirSync(path, { recursive, mode })`.
///
/// `recursive` picks between two behaviours the runtime has: without it node
/// reports `EEXIST` for a path that is already there, and with it every
/// missing parent is made. This used to pass `true` unconditionally, so the
/// first behaviour was unreachable.
pub fn mkdir<'a>(b: &mut Builder<'a>, cx: Args<'a>) -> R<(RValue, Ty, Repr)> {
    let path = path(b, &cx)?;
    let opts = b.open_or(&cx, 1, "mode")?;
    let recursive = b.flag_or(&opts, "recursive", false)?;
    // `0o777` where nothing said, which is node's own default and is a default
    // rather than the mode: `mkdir` puts it through the umask either way, so it
    // is `0o755` on a usual login.
    let mode = b.option_or(&opts, "mode", &Ty::Num, Repr::F64, Operand::Const(Const::F64(511f64.to_bits())))?;
    if answers_made(&cx.ty) {
        let out = cx.ty.clone();
        let rv = b.rt_call("ts_mkdir_made", vec![path, recursive, mode], out.clone(), Repr::F64);
        return Ok((rv, out, Repr::F64));
    }
    let rv = b.rt_call("ts_mkdir", vec![path, recursive, mode], Ty::Void, Repr::Int);
    Ok((rv, Ty::Void, Repr::Int))
}

/// `readdirSync(path, { recursive, withFileTypes })`.
///
/// `recursive` picks between two walks the runtime has, one reading a
/// directory and one reading a tree. `withFileTypes` decides what the walk
/// answers, which is a result type, so it is known while compiling.
pub fn readdir<'a>(b: &mut Builder<'a>, cx: Args<'a>) -> R<(RValue, Ty, Repr)> {
    let path = path(b, &cx)?;
    let opts = b.open(&cx, 1)?;
    let recursive = b.flag_or(&opts, "recursive", false)?;
    let typed = b.flag_known(&opts, "withFileTypes")?.unwrap_or(false);
    let out = cx.ty.clone();
    let rv = b.rt_call(
        if typed { "ts_readdir_types" } else { "ts_readdir" },
        vec![path, recursive],
        out.clone(),
        Repr::F64,
    );
    Ok((rv, out, Repr::F64))
}

/// The options a `stat` was handed, at argument `i`, held to what the rule
/// beside the member read them as.
///
/// `bigint` never reaches the runtime: a `Stats` and a `BigIntStats` are one
/// object, and which of them the call answers is `cx.ty` already. What is
/// left to do here is refuse what the rule could not see through, a name the
/// member does not take and a `bigint` that is not known while compiling,
/// since each of those is a `Stats` here and whatever the value says in node.
fn stat_options<'a>(
    b: &mut Builder<'a>,
    cx: &Args<'a>,
    i: usize,
    known: &[&str],
) -> R<Options<'a>> {
    let opts = b.open(cx, i)?;
    b.options_only(&opts, known, cx.name())?;
    b.flag_known(&opts, "bigint")?;
    Ok(opts)
}

/// `statSync(path, { bigint, throwIfNoEntry })` and its `lstat` twin.
pub fn stat<'a>(b: &mut Builder<'a>, cx: Args<'a>) -> R<(RValue, Ty, Repr)> {
    stat_or_lstat(b, cx, false)
}

pub fn lstat<'a>(b: &mut Builder<'a>, cx: Args<'a>) -> R<(RValue, Ty, Repr)> {
    stat_or_lstat(b, cx, true)
}

fn stat_or_lstat<'a>(
    b: &mut Builder<'a>,
    cx: Args<'a>,
    nofollow: bool,
) -> R<(RValue, Ty, Repr)> {
    let path = path(b, &cx)?;
    let opts = stat_options(b, &cx, 1, &["bigint", "throwIfNoEntry"])?;
    // `true` unless the call said otherwise, which is node's default: a path
    // that is not there is an error unless something asked for a question
    // instead of an answer.
    let throws = b.flag_or(&opts, "throwIfNoEntry", true)?;
    let out = cx.ty.clone();
    let rv = b.rt_call(
        "ts_stat",
        vec![path, Operand::Const(Const::Bool(nofollow)), throws],
        out.clone(),
        Repr::F64,
    );
    Ok((rv, out, cx.repr))
}

/// `fstatSync(fd, { bigint })`.
pub fn fstat<'a>(b: &mut Builder<'a>, cx: Args<'a>) -> R<(RValue, Ty, Repr)> {
    let Some(p) = cx.at(0) else {
        return err(b.file, cx.span, "`fstatSync` needs a descriptor");
    };
    let fd = b.passed_as(p, &Ty::Num, Repr::F64)?;
    stat_options(b, &cx, 1, &["bigint"])?;
    let out = cx.ty.clone();
    let rv = b.rt_call("ts_fstat_sync", vec![fd], out.clone(), Repr::F64);
    Ok((rv, out, cx.repr))
}

/// `stat(path, { bigint })` and `lstat`, promised.
pub fn stat_async<'a>(b: &mut Builder<'a>, cx: Args<'a>) -> R<(RValue, Ty, Repr)> {
    stat_or_lstat_async(b, cx, false)
}

pub fn lstat_async<'a>(b: &mut Builder<'a>, cx: Args<'a>) -> R<(RValue, Ty, Repr)> {
    stat_or_lstat_async(b, cx, true)
}

fn stat_or_lstat_async<'a>(
    b: &mut Builder<'a>,
    cx: Args<'a>,
    nofollow: bool,
) -> R<(RValue, Ty, Repr)> {
    let path = path(b, &cx)?;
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
pub fn fh_stat<'a>(b: &mut Builder<'a>, cx: Args<'a>) -> R<(RValue, Ty, Repr)> {
    let h = cx.receiver(b)?;
    stat_options(b, &cx, 0, &["bigint"])?;
    let out = cx.ty.clone();
    let rv = b.rt_call("ts_fh_stat", vec![h], out.clone(), Repr::F64);
    Ok((rv, out, Repr::F64))
}

// The word of flags the three `glob` helpers read, which `runtime/glob.c`
// names the same way. Nothing checks the two against each other, so they
// change together.
const GLOB_MANY: i64 = 1;
const GLOB_TYPES: i64 = 2;
const GLOB_CWD_URL: i64 = 4;

/// One option as the type it is wanted at, or as that type or `undefined`
/// where the value may be absent: an option that is not there and one written
/// `undefined` are the same thing to node, and the runtime reads both as the
/// null it is handed.
fn glob_option<'a>(b: &mut Builder<'a>, value: &'a Expression<'a>, want: Ty) -> R<Operand> {
    let want = if b.node_ty(value.node_id()).is_opt() { want.opt() } else { want };
    let (rv, t, r) = b.expr_as(value, &want, Repr::F64)?;
    Ok(b.materialise(rv, t, r))
}

/// Whether a pattern is one string rather than an array of them.
fn one_pattern(t: &Ty) -> bool {
    matches!(t.inner(), Ty::Str | Ty::StrLit(_) | Ty::StrSet(_))
}

/// A `glob`'s options, as the three operands its helper takes: `cwd`, the
/// `exclude` patterns and the `exclude` function.
///
/// Read in the order they were written, because each value is an expression
/// and node evaluates the literal top to bottom. `elem` is what a result is,
/// which is what an `exclude` function is asked about: the path, or the
/// `Dirent` under `withFileTypes`.
fn glob_options<'a>(
    b: &mut Builder<'a>,
    cx: &Cx<'a>,
    elem: &Ty,
    flags: &mut i64,
) -> R<[Operand; 3]> {
    let what = cx.name();
    let undef = Operand::Const(Const::Undef);
    let (mut cwd, mut patterns, mut function) = (undef.clone(), undef.clone(), undef);
    let properties = match arg_at(cx, 1).map(|e| e.without_parentheses()) {
        None => None,
        Some(Expression::ObjectExpression(o)) => Some(&o.properties),
        Some(_) => {
            return err(
                b.file,
                cx.span,
                format!("`{what}`'s options have to be written out at the call, as `{{ cwd: dir }}`"),
            )
        }
    };
    for p in properties.into_iter().flatten() {
        let ObjectPropertyKind::ObjectProperty(p) = p else {
            return err(b.file, cx.span, format!("`{what}`'s options take no spread"));
        };
        let Some(name) = p.key.static_name() else {
            return err(b.file, cx.span, format!("`{what}`'s options take a plain name"));
        };
        match name.as_ref() {
            // A `URL` is handed over as its text and turned into a path where
            // the walk is built, which is where node reads it too.
            "cwd" if matches!(b.node_ty(p.value.node_id()).inner(), Ty::Url) => {
                let (rv, t, r) = b.expr(&p.value)?;
                let url = b.materialise(rv, t, r);
                let rv = b.rt_call("ts_url_href", vec![url], Ty::Str, Repr::F64);
                cwd = b.into_temp(rv, Ty::Str, Repr::F64);
                *flags |= GLOB_CWD_URL;
            }
            "cwd" => cwd = glob_option(b, &p.value, Ty::Str)?,
            "exclude" if matches!(b.node_ty(p.value.node_id()).inner(), Ty::Fn(_)) => {
                let asked = Ty::Fn(Arc::new(crate::ty::FnTy::new(vec![elem.clone()], Ty::Bool)));
                function = glob_option(b, &p.value, asked)?;
            }
            "exclude" => patterns = glob_option(b, &p.value, Ty::Array(Arc::new(Ty::Str)))?,
            // Read by the rule beside the member, which is what `elem` is.
            "withFileTypes" => {
                if !matches!(p.value.without_parentheses(), Expression::BooleanLiteral(_)) {
                    return err(
                        b.file,
                        cx.span,
                        "`withFileTypes` has to be written as `true` or `false` here",
                    );
                }
            }
            // Each is a branch of node's walk that was not transcribed with
            // the rest, and taking the option without it would answer a
            // different tree and look as if it had worked.
            "followSymlinks" => {
                return err(
                    b.file,
                    cx.span,
                    format!(
                        "`{what}`'s `followSymlinks` is not built: the walk here leaves \
                         a link alone under `**`, which is node's without the option"
                    ),
                )
            }
            "maxDepth" => {
                return err(
                    b.file,
                    cx.span,
                    format!(
                        "`{what}`'s `maxDepth` is not built: the walk here has no depth \
                         to stop at, which is node's without the option"
                    ),
                )
            }
            other => {
                return err(
                    b.file,
                    cx.span,
                    format!(
                        "`{what}` has no `{other}` option; it takes cwd and exclude and \
                         withFileTypes"
                    ),
                )
            }
        }
    }
    Ok([cwd, patterns, function])
}

/// What a `glob` call wrote, evaluated: the pattern as it is held, and the
/// options as the operands the helper takes.
struct GlobArgs {
    pattern: Operand,
    held: Ty,
    /// The pattern is typed `string | string[]`, so which of the two it is
    /// is known only as the program runs.
    either: bool,
    options: [Operand; 3],
    flags: i64,
}

/// The pattern and then the options, each where it was written.
fn glob_args<'a>(b: &mut Builder<'a>, cx: &Cx<'a>, elem: &Ty) -> R<GlobArgs> {
    let Some(pe) = arg_at(cx, 0) else {
        return err(b.file, cx.span, format!("`{}` needs a pattern", cx.name()));
    };
    let held = b.node_ty(pe.node_id());
    let either = !one_pattern(&held) && b.a.tagged_members(held.inner()).is_some();
    let (rv, held, r) = if either {
        b.expr(pe)?
    } else {
        let want = if one_pattern(&held) { Ty::Str } else { Ty::Array(Arc::new(Ty::Str)) };
        b.expr_as(pe, &want, Repr::F64)?
    };
    let pattern = b.materialise(rv, held.clone(), r);
    let mut flags = if matches!(elem, Ty::Dirent) { GLOB_TYPES } else { 0 };
    let options = glob_options(b, cx, elem, &mut flags)?;
    Ok(GlobArgs { pattern, held, either, options, flags })
}

/// The call itself. A pattern that is either shape is one call per member
/// with the flag each needs; everything was evaluated before the branch, so
/// the arguments are still read once and in the order they were written.
fn glob_call<'a>(
    b: &mut Builder<'a>,
    args: GlobArgs,
    helper: &'static str,
    out: Ty,
    span: Span,
) -> R<(RValue, Ty, Repr)> {
    let GlobArgs { pattern, held, either, options: [cwd, patterns, function], flags } = args;
    let call = |b: &mut Builder<'a>, pattern: Operand, many: bool| {
        let flags = if many { flags | GLOB_MANY } else { flags };
        b.rt_call(
            helper,
            vec![
                pattern,
                cwd.clone(),
                patterns.clone(),
                function.clone(),
                Operand::Const(Const::Int(flags)),
            ],
            out.clone(),
            Repr::F64,
        )
    };
    if !either {
        return Ok((call(b, pattern, !one_pattern(&held)), out.clone(), Repr::F64));
    }
    b.dispatch_members(pattern, held.inner(), out.clone(), Repr::F64, span, |b, value, member| {
        let many = !one_pattern(&member);
        let want = if many { Ty::Array(Arc::new(Ty::Str)) } else { Ty::Str };
        let (rv, t, r) = b.convert(RValue::Use(value), member, Repr::F64, &want, Repr::F64);
        let pattern = b.materialise(rv, t, r);
        Ok((call(b, pattern, many), out.clone(), Repr::F64))
    })
}

/// `globSync(pattern, { cwd, exclude, withFileTypes })`.
pub fn glob<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let out = cx.ty.clone();
    let elem = match out.inner() {
        Ty::Array(inner) => (**inner).clone(),
        other => other.clone(),
    };
    let args = glob_args(b, &cx, &elem)?;
    glob_call(b, args, "ts_glob", out, cx.span)
}

/// `fsPromises.glob`, which answers the generator and has read nothing yet.
pub fn glob_iter<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let out = cx.ty.clone();
    let elem = match out.inner() {
        Ty::AsyncGen(inner) => (**inner).clone(),
        other => other.clone(),
    };
    let args = glob_args(b, &cx, &elem)?;
    glob_call(b, args, "ts_glob_iter", out, cx.span)
}

/// `fs.glob(pattern[, options], callback)`.
///
/// The callback is evaluated before the walk is started, an argument being
/// evaluated before the call it is passed to, and what it is handed is read
/// off the options the rule beside the member has already held it to.
pub fn glob_callback<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let last = cx.call.arguments.len().saturating_sub(1);
    let Some(cb) = cx.call.arguments.last().and_then(|a| a.as_expression()) else {
        return err(b.file, cx.span, "`glob` needs a callback");
    };
    let before = cx.upto(last);
    let typed = b.literal_flag(arg_at(&before, 1), "withFileTypes", cx.span)?;
    let elem = if typed { Ty::Dirent } else { Ty::Str };
    let value = Ty::Array(Arc::new(elem.clone()));
    let args = glob_args(b, &before, &elem)?;
    let slot = Ty::Fn(Arc::new(b.callback_shape(&value, &[], cx.span)?));
    let (rv, t, r) = b.expr_as(cb, &slot, Repr::F64)?;
    let callback = b.materialise(rv, t.clone(), r);
    let ty = Ty::Promise(Arc::new(value.clone()));
    let (rv, ty, pr) = glob_call(b, args, "ts_glob_all", ty, cx.span)?;
    let promise = b.materialise(rv, ty, pr);
    b.callback_reaction_over(promise, &value, &[], (RValue::Use(callback), t, r), cx.span)?;
    Ok((RValue::Use(Operand::Const(Const::Undef)), Ty::Void, Repr::Int))
}

/// The keys `cpSync` reads. An options object naming anything else is refused,
/// because the alternative is an option written and silently dropped: `filter`
/// is a callback the runtime would have to call back into TypeScript for, and
/// `preserveTimestamps` and `dereference` are behaviours this does not have.
const CP_OPTIONS: &[&str] = &["recursive", "force", "errorOnExist"];

/// What a copy was handed: where from, where to, and its three flags.
fn cp_args<'a>(b: &mut Builder<'a>, cx: &Args<'a>) -> R<[Operand; 5]> {
    let from = path(b, cx)?;
    let Some(to) = cx.at(1) else {
        return err(b.file, cx.span, format!("`{}` needs somewhere to copy to", cx.name()));
    };
    let to = b.passed_as(to, &Ty::Str, Repr::F64)?;
    let opts = b.open(cx, 2)?;
    only_options(b, &opts, CP_OPTIONS)?;
    let recursive = b.flag_or(&opts, "recursive", false)?;
    // Node overwrites unless told not to, so this one defaults to on.
    let force = b.flag_or(&opts, "force", true)?;
    let exists = b.flag_or(&opts, "errorOnExist", false)?;
    Ok([from, to, recursive, force, exists])
}

/// `cpSync(from, to, { recursive, force, errorOnExist })`.
pub fn cp<'a>(b: &mut Builder<'a>, cx: Args<'a>) -> R<(RValue, Ty, Repr)> {
    let args = cp_args(b, &cx)?;
    let rv = b.rt_call("ts_cp", args.to_vec(), Ty::Void, Repr::Int);
    Ok((rv, Ty::Void, Repr::Int))
}

/// The same, promised. `2` is `CP_DIR` in `src/api/fs_promises.rs`: which of
/// node's own errors a directory raises, the syscall having none to give.
pub fn cp_async<'a>(b: &mut Builder<'a>, cx: Args<'a>) -> R<(RValue, Ty, Repr)> {
    let [from, to, recursive, force, exists] = cp_args(b, &cx)?;
    let out = Ty::Promise(Arc::new(Ty::Void));
    let rv = b.rt_call(
        "ts_cp_async",
        vec![from, to, Operand::Const(Const::Int(2)), recursive, force, exists],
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
fn only_options<'a>(b: &mut Builder<'a>, opts: &Options<'a>, known: &[&str]) -> R<()> {
    match b.option_keys(opts).into_iter().find(|name| !known.contains(&name.as_str())) {
        Some(name) => err(
            b.file,
            opts.span(),
            format!("`{name}` is not an option this reads; it takes {}", known.join(", ")),
        ),
        None => Ok(()),
    }
}

/// `mkdir(path, { recursive, mode })` and `rm(path, { recursive, force })`,
/// promised, each flag picking between behaviours the runtime has as the
/// sync half's does.
pub fn mkdir_async<'a>(b: &mut Builder<'a>, cx: Args<'a>) -> R<(RValue, Ty, Repr)> {
    let path = path(b, &cx)?;
    let opts = b.open_or(&cx, 1, "mode")?;
    let recursive = b.flag_or(&opts, "recursive", false)?;
    let mode = b.option_or(&opts, "mode", &Ty::Num, Repr::F64, Operand::Const(Const::F64(511f64.to_bits())))?;
    if answers_made(&cx.ty) {
        let out = cx.ty.clone();
        // What the promise settles with is a string or nothing, which is a
        // type of this program's own: a promise says what it holds by the
        // operations it was made with, and a reader of it as another type
        // asks which those are.
        let settles = match out.inner() {
            Ty::Promise(inner) => (**inner).clone(),
            other => other.clone(),
        };
        let ops = Operand::Const(Const::ValueOps(settles));
        let rv = b.rt_call("ts_mkdir_made_async", vec![path, recursive, mode, ops], out.clone(), Repr::F64);
        return Ok((rv, out, Repr::F64));
    }
    let out = Ty::Promise(Arc::new(Ty::Void));
    let rv = b.rt_call("ts_mkdir_async", vec![path, recursive, mode], out.clone(), Repr::F64);
    Ok((rv, out, Repr::F64))
}

pub fn rm_async<'a>(b: &mut Builder<'a>, cx: Args<'a>) -> R<(RValue, Ty, Repr)> {
    let path = path(b, &cx)?;
    let opts = b.open(&cx, 1)?;
    let recursive = b.flag_or(&opts, "recursive", false)?;
    let force = b.flag_or(&opts, "force", false)?;
    let out = Ty::Promise(Arc::new(Ty::Void));
    // The `1` is `RM_DIR` in `src/api/fs_promises.rs`: which of node's own
    // errors a directory raises, the syscall having none to give.
    let rv = b.rt_call(
        "ts_rm_async",
        vec![path, Operand::Const(Const::Int(1)), recursive, force],
        out.clone(),
        Repr::F64,
    );
    Ok((rv, out, Repr::F64))
}

/// `readdir(path, { recursive, withFileTypes })`, promised.
pub fn readdir_async<'a>(b: &mut Builder<'a>, cx: Args<'a>) -> R<(RValue, Ty, Repr)> {
    let path = path(b, &cx)?;
    let opts = b.open(&cx, 1)?;
    let recursive = b.flag_or(&opts, "recursive", false)?;
    let typed = b.flag_known(&opts, "withFileTypes")?.unwrap_or(false);
    let out = cx.ty.clone();
    let rv = b.rt_call(
        "ts_readdir_async",
        vec![path, recursive, Operand::Const(Const::Bool(typed))],
        out.clone(),
        Repr::F64,
    );
    Ok((rv, out, Repr::F64))
}

/// `rmSync(path, { recursive, force })`.
///
/// Each flag picks between behaviours: without the first a directory is
/// node's own `EISDIR` error, and without the second a missing path is
/// `ENOENT` rather than nothing.
pub fn rm<'a>(b: &mut Builder<'a>, cx: Args<'a>) -> R<(RValue, Ty, Repr)> {
    let path = path(b, &cx)?;
    let opts = b.open(&cx, 1)?;
    let recursive = b.flag_or(&opts, "recursive", false)?;
    let force = b.flag_or(&opts, "force", false)?;
    let rv = b.rt_call("ts_rm", vec![path, recursive, force], Ty::Void, Repr::Int);
    Ok((rv, Ty::Void, Repr::Int))
}

// ------------------------------------------------------- the promised half
//
// The same three answers as above, from the same reading of the arguments,
// with the async helpers behind them.

/// `readFile(path)`, `readFile(path, "utf8")` and the options-object spelling.
pub fn read_file_async<'a>(b: &mut Builder<'a>, cx: Args<'a>) -> R<(RValue, Ty, Repr)> {
    let path = path(b, &cx)?;
    let (helper, args, inner) = match reads(b, &cx, 1)? {
        Reads::Bytes => ("ts_read_file_bytes_async", vec![path], Ty::TypedArray(crate::ty::Prim::U8B)),
        Reads::Utf8 => ("ts_read_file_async", vec![path], Ty::Str),
        Reads::Encoded(name) => ("ts_read_file_enc_async", vec![path, name], Ty::Str),
    };
    let out = Ty::Promise(Arc::new(inner));
    let rv = b.rt_call(helper, args, out.clone(), Repr::F64);
    Ok((rv, out, Repr::F64))
}

pub fn write_file_async<'a>(b: &mut Builder<'a>, cx: Args<'a>) -> R<(RValue, Ty, Repr)> {
    write_or_append_async(b, cx, false)
}

pub fn append_file_async<'a>(b: &mut Builder<'a>, cx: Args<'a>) -> R<(RValue, Ty, Repr)> {
    write_or_append_async(b, cx, true)
}

/// A promised write of bytes, opened the way the options say where they do.
fn write_bytes_async<'a>(
    b: &mut Builder<'a>,
    path: Operand,
    bytes: Operand,
    opens: Option<Opens>,
    append: Operand,
) -> (RValue, Ty, Repr) {
    let out = Ty::Promise(Arc::new(Ty::Void));
    let rv = match opens {
        None => b.rt_call("ts_write_file_bytes_async", vec![path, bytes, append], out.clone(), Repr::F64),
        Some(Opens { flag, mode }) => b.rt_call(
            "ts_write_file_bytes_async_as",
            vec![path, bytes, flag, mode, append],
            out.clone(),
            Repr::F64,
        ),
    };
    (rv, out, Repr::F64)
}

fn write_or_append_async<'a>(
    b: &mut Builder<'a>,
    cx: Args<'a>,
    append: bool,
) -> R<(RValue, Ty, Repr)> {
    let path = path(b, &cx)?;
    let Some(data) = cx.at(1) else {
        return err(b.file, cx.span, format!("`{}` needs something to write", cx.name()));
    };
    let flag = Operand::Const(Const::Bool(append));
    let out = Ty::Promise(Arc::new(Ty::Void));
    if !writes_text(b, &cx, data)? {
        let bytes = b.passed_as(data, &Ty::TypedArray(crate::ty::Prim::U8), Repr::F64)?;
        let opts = b.open_or(&cx, 2, "encoding")?;
        let opens = opens(b, &cx, &opts)?;
        return Ok(write_bytes_async(b, path, bytes, opens, flag));
    }
    let text = b.passed_as(data, &Ty::Str, Repr::F64)?;
    let opts = b.open_or(&cx, 2, "encoding")?;
    // A string in an encoding that is not UTF-8 is that encoding's bytes, and
    // turning it into them is not a syscall, so it happens here and the
    // promise is over the write alone.
    let name = match encoding(b, &opts)? {
        Encoding::None => None,
        Encoding::Known(e) if is_utf8(&e) => None,
        Encoding::Known(e) => Some(Operand::Const(Const::Str(b.intern(&e)))),
        Encoding::Runs { name, .. } => Some(name),
    };
    let opens = opens(b, &cx, &opts)?;
    match (name, opens) {
        (Some(name), opens) => {
            let bytes = encoded(b, text, name);
            Ok(write_bytes_async(b, path, bytes, opens, flag))
        }
        (None, None) => {
            let rv = b.rt_call("ts_write_file_async", vec![path, text, flag], out.clone(), Repr::F64);
            Ok((rv, out, Repr::F64))
        }
        (None, Some(Opens { flag: how, mode })) => {
            let rv =
                b.rt_call("ts_write_file_async_as", vec![path, text, how, mode, flag], out.clone(), Repr::F64);
            Ok((rv, out, Repr::F64))
        }
    }
}

// ------------------------------------------------------- from a descriptor
//
// The same three answers again, with the receiver where the path was. A
// `FileHandle` is the path, so every argument index is one to the left, and
// a descriptor is already open, so there is no flag or mode to read.

pub fn fh_read_file<'a>(b: &mut Builder<'a>, cx: Args<'a>) -> R<(RValue, Ty, Repr)> {
    let recv = cx.receiver(b)?;
    let (helper, args, inner) = match reads(b, &cx, 0)? {
        Reads::Bytes => ("ts_fh_read_file_bytes", vec![recv], Ty::TypedArray(crate::ty::Prim::U8B)),
        Reads::Utf8 => ("ts_fh_read_file", vec![recv], Ty::Str),
        Reads::Encoded(name) => ("ts_fh_read_file_enc", vec![recv, name], Ty::Str),
    };
    let out = Ty::Promise(Arc::new(inner));
    let rv = b.rt_call(helper, args, out.clone(), Repr::F64);
    Ok((rv, out, Repr::F64))
}

pub fn fh_write_file<'a>(b: &mut Builder<'a>, cx: Args<'a>) -> R<(RValue, Ty, Repr)> {
    fh_write_or_append(b, cx, false)
}

pub fn fh_append_file<'a>(b: &mut Builder<'a>, cx: Args<'a>) -> R<(RValue, Ty, Repr)> {
    fh_write_or_append(b, cx, true)
}

fn fh_write_or_append<'a>(
    b: &mut Builder<'a>,
    cx: Args<'a>,
    append: bool,
) -> R<(RValue, Ty, Repr)> {
    let recv = cx.receiver(b)?;
    let Some(data) = cx.at(0) else {
        return err(b.file, cx.span, format!("`{}` needs something to write", cx.name()));
    };
    let flag = Operand::Const(Const::Bool(append));
    let out = Ty::Promise(Arc::new(Ty::Void));
    if !writes_text(b, &cx, data)? {
        let bytes = b.passed_as(data, &Ty::TypedArray(crate::ty::Prim::U8), Repr::F64)?;
        let rv = b.rt_call("ts_fh_write_file_bytes", vec![recv, bytes, flag], out.clone(), Repr::F64);
        return Ok((rv, out, Repr::F64));
    }
    let text = b.passed_as(data, &Ty::Str, Repr::F64)?;
    let opts = b.open_or(&cx, 1, "encoding")?;
    let name = match encoding(b, &opts)? {
        Encoding::None => None,
        Encoding::Known(e) if is_utf8(&e) => None,
        Encoding::Known(e) => Some(Operand::Const(Const::Str(b.intern(&e)))),
        Encoding::Runs { name, .. } => Some(name),
    };
    match name {
        Some(name) => {
            let bytes = encoded(b, text, name);
            let rv = b.rt_call("ts_fh_write_file_bytes", vec![recv, bytes, flag], out.clone(), Repr::F64);
            Ok((rv, out, Repr::F64))
        }
        None => {
            let rv = b.rt_call("ts_fh_write_file", vec![recv, text, flag], out.clone(), Repr::F64);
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
        let want = Ty::Array(Arc::new(Ty::TypedArray(crate::ty::Prim::U8B)));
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
pub fn opendir<'a>(b: &mut Builder<'a>, cx: Args<'a>) -> R<(RValue, Ty, Repr)> {
    let path = path(b, &cx)?;
    no_dir_options(b, &cx)?;
    let rv = b.rt_call("ts_opendir", vec![path], Ty::Dir, Repr::F64);
    Ok((rv, Ty::Dir, Repr::F64))
}

/// The same, on a pool thread.
pub fn opendir_async<'a>(b: &mut Builder<'a>, cx: Args<'a>) -> R<(RValue, Ty, Repr)> {
    let path = path(b, &cx)?;
    no_dir_options(b, &cx)?;
    let out = Ty::Promise(Arc::new(Ty::Dir));
    let rv = b.rt_call("ts_opendir_async", vec![path], out.clone(), Repr::F64);
    Ok((rv, out, Repr::F64))
}

/// The three node takes, each refused by name and with its own reason.
///
/// Not `options_only` with an empty list, which would say "it takes" and then
/// nothing: three options refused for three different reasons is three
/// sentences, and a program author reading one wants the reason rather than
/// the list it is missing from.
fn no_dir_options<'a>(b: &mut Builder<'a>, cx: &Args<'a>) -> R<()> {
    let what = cx.name();
    let opts = b.open(cx, 1)?;
    // The first is enough: every one of them is refused, so there is nothing
    // the rest could add but a second sentence about the same call.
    let Some(name) = b.option_keys(&opts).into_iter().next() else { return Ok(()) };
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
        other => return err(b.file, cx.span, format!("`{what}` has no `{other}` option")),
    };
    err(b.file, cx.span, format!("`{what}`'s `{name}` is {why}, and is not built"))
}

/// `createReadStream(path, options)`, whose options are each refused by name.
pub fn create_read_stream<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let path = path_of(b, &cx, "createReadStream")?;
    // `highWaterMark` is the one option built: how much each read asks for,
    // which is how long each chunk is. Alone, since every other option is
    // refused and the first one written is the one that says why.
    let mut mark = Operand::Const(Const::F64(f64::NAN.to_bits()));
    let sized = match arg_at(&cx, 1).map(|e| e.without_parentheses()) {
        Some(Expression::ObjectExpression(o)) => match o.properties.as_slice() {
            [ObjectPropertyKind::ObjectProperty(p)] if crate::infer::prop_name(&p.key).as_deref() == Some("highWaterMark") => {
                Some(&p.value)
            }
            _ => None,
        },
        _ => None,
    };
    match sized {
        Some(value) => {
            let (rv, t, r) = b.expr_as(value, &Ty::Num, Repr::F64)?;
            mark = b.materialise(rv, t, r);
        }
        None => no_stream_options(b, arg_at(&cx, 1), &cx, "createReadStream")?,
    }
    let out = read_stream_ty();
    let rv = b.rt_call("ts_create_read_stream", vec![path, mark], out.clone(), Repr::F64);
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
    Ty::Readable(Arc::new(Ty::TypedArray(crate::ty::Prim::U8B)))
}

fn write_stream_ty() -> Ty {
    Ty::Writable(Arc::new(Ty::TypedArray(crate::ty::Prim::U8B)))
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
    let out = Ty::Promise(Arc::new(value.clone()));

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
        crate::api::Lower::Args(lower) => {
            let inner = Args {
                member: m,
                passed: Builder::written_args(cx.call, Some(visible)),
                recv: None,
                recv_ty: Ty::Void,
                ty: out.clone(),
                repr: Repr::F64,
                span: cx.span,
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
    Ty::Fn(Arc::new(crate::ty::FnTy::new(vec![Ty::Stats, Ty::Stats], Ty::Void)))
}

/// `fs.watchFile(path[, options], listener)`.
///
/// The options sit between the path and the listener, which is node's shape
/// and the one `crate::api::param_at` exists for. Written out at the call or
/// held in a name, each is read off it here, so the interval reaches the
/// runtime as a number and the flag as what it is rather than as an object to
/// walk.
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

/// `fs.watch(path[, options][, listener])`.
///
/// The listener is the last argument where it is a function, and the options
/// sit between it and the path. `encoding` is built for the spellings of UTF-8,
/// which is node's default; `recursive` is node's own walk over the tree
/// rather than the kernel's, and is refused where it is anything but `false`.
pub fn watch<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let path = path_of(b, &cx, "watch")?;
    let listener = (cx.call.arguments.len() > 1)
        .then(|| cx.call.arguments.last().and_then(|a| a.as_expression()))
        .flatten()
        .filter(|e| matches!(b.node_ty(e.node_id()).inner(), Ty::Fn(_)));
    let opts = arg_at(&cx, 1).filter(|o| listener.is_none_or(|l| !std::ptr::eq(*o, l)));
    if let Some(o) = opts {
        b.reject_unknown_options(o, &["persistent", "encoding", "recursive"], "watch", cx.span)?;
        if let Expression::ObjectExpression(lit) = o.without_parentheses() {
            for p in &lit.properties {
                let ObjectPropertyKind::ObjectProperty(p) = p else { continue };
                let Some(name) = crate::infer::prop_name(&p.key) else { continue };
                let fine = match (name.as_str(), p.value.without_parentheses()) {
                    ("encoding", Expression::StringLiteral(s)) => {
                        matches!(s.value.as_str(), "utf8" | "utf-8" | "UTF-8" | "UTF8")
                    }
                    ("recursive", Expression::BooleanLiteral(v)) => !v.value,
                    ("encoding" | "recursive", _) => false,
                    _ => true,
                };
                if !fine {
                    return err(
                        b.file,
                        cx.span,
                        format!(
                            "`watch`'s `{name}` is built as `encoding: \"utf8\"` and \
                             `recursive: false`: a filename as a `Buffer` and node's own \
                             walk over a tree are not built"
                        ),
                    );
                }
            }
        } else {
            let held = b.options_of(Some(o), String::new, cx.span)?;
            if b.option_named(&held, "encoding")? || b.option_named(&held, "recursive")? {
                return err(b.file, cx.span, "`watch`'s `encoding` and `recursive` have to be written out at the call");
            }
        }
    }
    let persistent = b
        .option_as(opts, "persistent", &Ty::Bool, Repr::Int, cx.span)?
        .unwrap_or(Operand::Const(Const::Bool(true)));
    let cb = match listener {
        Some(l) => {
            let want = (cx.member.params)(&Ty::Void).last().cloned().unwrap_or(Ty::Void);
            let (rv, t, r) = b.expr_as(l, &want, Repr::F64)?;
            b.materialise(rv, t, r)
        }
        None => Operand::Const(Const::Undef),
    };
    let rv = b.rt_call("ts_fs_watch", vec![path, persistent, cb], Ty::FsWatcher, Repr::F64);
    Ok((rv, Ty::FsWatcher, Repr::F64))
}

/// `ref()` and `unref()` on an `FSWatcher`, which answer it.
pub fn fs_watcher<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let recv = cx.receiver(b)?;
    let helper = if cx.name() == "ref" { "ts_fswatcher_ref" } else { "ts_fswatcher_unref" };
    let call = b.rt_call(helper, vec![recv.clone()], Ty::Void, Repr::Int);
    b.emit(StmtKind::Eval(call));
    Ok((RValue::Use(recv), Ty::FsWatcher, cx.repr))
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

/// A time argument as the seconds node reads it: a number as it is, a
/// numeric string as the number it spells, and a `Date` as its milliseconds
/// over a thousand. Which of the three is the argument's type to say.
fn seconds_at<'a>(b: &mut Builder<'a>, cx: &Args<'a>, i: usize) -> R<Operand> {
    let Some(p) = cx.at(i) else {
        return err(b.file, cx.span, "a time is missing here");
    };
    match b.passed_ty(p).inner() {
        Ty::Date => {
            let (date, _, _) = b.passed(p)?;
            let ms = b.rt_call("ts_date_time", vec![date], Ty::Num, Repr::F64);
            let ms = b.materialise(ms, Ty::Num, Repr::F64);
            let s = RValue::Binary(BinOp::Div, ms, Operand::Const(Const::F64(1000f64.to_bits())));
            Ok(b.materialise(s, Ty::Num, Repr::F64))
        }
        Ty::Str | Ty::StrLit(_) => {
            let (text, t, r) = b.passed(p)?;
            let (rv, t, r) = b.to_number_op(text, &t, r, Repr::F64, cx.span)?;
            Ok(b.materialise(rv, t, r))
        }
        held if held.is_num() => b.passed_as(p, &Ty::Num, Repr::F64),
        other => err(
            b.file,
            cx.span,
            format!(
                "a time here is seconds since the epoch or a `Date`, and which of them decides how it is \
                 read; this is a `{}`, so call `{}` where the time's type says which",
                b.a.show(other),
                cx.name()
            ),
        ),
    }
}

fn utimes_args<'a>(b: &mut Builder<'a>, cx: &Args<'a>, first: &Ty) -> R<Vec<Operand>> {
    let Some(p) = cx.at(0) else {
        return err(b.file, cx.span, "a path or a descriptor is missing here");
    };
    let target = b.passed_as(p, first, Repr::F64)?;
    let atime = seconds_at(b, cx, 1)?;
    let mtime = seconds_at(b, cx, 2)?;
    Ok(vec![target, atime, mtime])
}

fn utimes_on<'a>(b: &mut Builder<'a>, cx: Args<'a>, follow_not: bool) -> R<(RValue, Ty, Repr)> {
    let mut args = utimes_args(b, &cx, &Ty::Str)?;
    args.push(Operand::Const(Const::Bool(follow_not)));
    let call = b.rt_call("ts_utimes", args, Ty::Void, Repr::Int);
    b.emit(StmtKind::Eval(call));
    Ok((RValue::Use(Operand::Const(Const::Undef)), Ty::Void, Repr::Int))
}

pub fn utimes_sync<'a>(b: &mut Builder<'a>, cx: Args<'a>) -> R<(RValue, Ty, Repr)> {
    utimes_on(b, cx, false)
}

pub fn lutimes_sync<'a>(b: &mut Builder<'a>, cx: Args<'a>) -> R<(RValue, Ty, Repr)> {
    utimes_on(b, cx, true)
}

pub fn futimes_sync<'a>(b: &mut Builder<'a>, cx: Args<'a>) -> R<(RValue, Ty, Repr)> {
    let args = utimes_args(b, &cx, &Ty::Num)?;
    let call = b.rt_call("ts_futimes_sync", args, Ty::Void, Repr::Int);
    b.emit(StmtKind::Eval(call));
    Ok((RValue::Use(Operand::Const(Const::Undef)), Ty::Void, Repr::Int))
}

fn utimes_promise<'a>(b: &mut Builder<'a>, cx: Args<'a>, follow_not: bool) -> R<(RValue, Ty, Repr)> {
    let mut args = utimes_args(b, &cx, &Ty::Str)?;
    args.push(Operand::Const(Const::Bool(follow_not)));
    let out = Ty::Promise(Arc::new(Ty::Void));
    let rv = b.rt_call("ts_utimes_async", args, out.clone(), Repr::F64);
    Ok((rv, out, Repr::F64))
}

pub fn utimes_async<'a>(b: &mut Builder<'a>, cx: Args<'a>) -> R<(RValue, Ty, Repr)> {
    utimes_promise(b, cx, false)
}

pub fn lutimes_async<'a>(b: &mut Builder<'a>, cx: Args<'a>) -> R<(RValue, Ty, Repr)> {
    utimes_promise(b, cx, true)
}
