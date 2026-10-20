//! `node:child_process`'s synchronous half.

use std::sync::Arc;
use super::super::*;
use super::Cx;

/// Which argument the options were written at, or none where there are none.
///
/// The last one, unless it is the argument list: `execFileSync(file, args,
/// options)` and `execFileSync(file, options)` are both node's, so the
/// position is not fixed. What decides it is the type, which is the same test
/// `output_ty` in `src/api/child_process.rs` makes, so the rule and this
/// cannot come to disagree about which argument they are reading.
///
/// One that is not written out at the call is refused rather than ignored, and
/// `option_as` is what says so: it is the reader for every one of these.
fn options_of<'a>(b: &Builder<'a>, cx: &Cx<'a>) -> Option<&'a Expression<'a>> {
    for i in (1..cx.call.arguments.len()).rev() {
        let Some(e) = cx.call.arguments.get(i).and_then(|a| a.as_expression()) else {
            continue;
        };
        if !matches!(b.node_ty(e.node_id()).inner(), Ty::Array(_)) {
            return Some(e);
        }
    }
    None
}

/// The two node takes that this runs a command with, and a reason for each of
/// the rest.
///
/// `stdio` is where `spawnSync` reads its routes into, which the other two
/// have no use for: they answer the child's output, so there is nothing left
/// for it to select.
fn cwd_and_input<'a>(
    b: &mut Builder<'a>,
    cx: &Cx<'a>,
    opts: Option<&'a Expression<'a>>,
    mut stdio: Option<&mut i64>,
) -> R<(Operand, Operand)> {
    let what = cx.name();
    if let Some(Expression::ObjectExpression(o)) = opts.map(Expression::without_parentheses) {
        for p in &o.properties {
            let ObjectPropertyKind::ObjectProperty(p) = p else {
                return err(b.file, cx.span, format!("`{what}` options take no spread"));
            };
            let Some(name) = crate::infer::prop_name(&p.key) else {
                return err(b.file, cx.span, format!("`{what}`'s options have to be written out here"));
            };
            let why = match name.as_str() {
                "cwd" | "encoding" | "input" => continue,
                "stdio" if stdio.is_some() => {
                    let bits = stdio_bits(b, cx, &p.value)?;
                    if let Some(out) = stdio.as_deref_mut() {
                        *out = bits;
                    }
                    continue;
                }
                "env" => {
                    "the environment the child is given, which this hands over \
                     whole from `process.env` rather than replacing"
                }
                "timeout" | "killSignal" => {
                    "a deadline and the signal that enforces it, which needs \
                     the loop watching a pid and this call does not reach the \
                     loop at all"
                }
                "maxBuffer" => {
                    "a cap on what the child may write, and this reads \
                     whatever it wrote: node truncates and fails there, and \
                     answering less than the child produced under a name that \
                     says otherwise would be worse"
                }
                "shell" => {
                    "which shell a command line goes through, and there are \
                     two members here rather than a flag: `execSync` is \
                     `/bin/sh` and `execFileSync` is no shell at all"
                }
                "stdio" => {
                    "where the child's three descriptors go, and these two \
                     answer its output, so there is nothing left for it to \
                     select"
                }
                "uid" | "gid" => {
                    "the child's credentials, which `posix_spawn` sets through \
                     an attribute this does not build"
                }
                "windowsHide" | "windowsVerbatimArguments" => {
                    "a Windows console, and nothing here builds for Windows"
                }
                other => {
                    return err(b.file, cx.span, format!("`{what}` has no `{other}` option"))
                }
            };
            return err(b.file, cx.span, format!("`{what}`'s `{name}` is {why}, and is not built"));
        }
    }
    let cwd = b.option_as(opts, "cwd", &Ty::Str, Repr::F64, cx.span)?;
    let input = b.option_as(opts, "input", &Ty::Str, Repr::F64, cx.span)?;
    Ok((
        cwd.unwrap_or(Operand::Const(Const::Undef)),
        input.unwrap_or(Operand::Const(Const::Undef)),
    ))
}

/// Whichever helper the result type asks for: the bytes the child wrote, or
/// those bytes decoded, which is what the encoding written at the call
/// decides.
fn helper(cx: &Cx<'_>, bytes: &'static str, text: &'static str) -> &'static str {
    if matches!(cx.ty.inner(), Ty::Str) { text } else { bytes }
}

pub fn exec_sync<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let Some(e) = cx.call.arguments.first().and_then(|a| a.as_expression()) else {
        return err(b.file, cx.span, "`execSync` needs a command");
    };
    let (rv, t, r) = b.expr_as(e, &Ty::Str, Repr::F64)?;
    let command = b.materialise(rv, t, r);
    let opts = options_of(b, &cx);
    let (cwd, input) = cwd_and_input(b, &cx, opts, None)?;
    let name = helper(&cx, "ts_exec_sync", "ts_exec_sync_text");
    let rv = b.rt_call(name, vec![command, cwd, input], cx.ty.clone(), Repr::F64);
    Ok((rv, cx.ty, Repr::F64))
}

pub fn exec_file_sync<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let Some(e) = cx.call.arguments.first().and_then(|a| a.as_expression()) else {
        return err(b.file, cx.span, "`execFileSync` needs a file to run");
    };
    let (rv, t, r) = b.expr_as(e, &Ty::Str, Repr::F64)?;
    let file = b.materialise(rv, t, r);
    // The argument list, where one was written: the second argument unless it
    // is the options object, which is what `options_of` already decided.
    let opts = options_of(b, &cx);
    let listed = cx
        .call
        .arguments
        .get(1)
        .and_then(|a| a.as_expression())
        .filter(|e| opts.is_none_or(|o| !std::ptr::eq(*e, o)));
    let args = args_of(b, listed)?;
    let (cwd, input) = cwd_and_input(b, &cx, opts, None)?;
    let name = helper(&cx, "ts_exec_file_sync", "ts_exec_file_sync_text");
    let rv = b.rt_call(name, vec![file, args, cwd, input], cx.ty.clone(), Repr::F64);
    Ok((rv, cx.ty, Repr::F64))
}

/// The argument list as written, or an empty one where none was.
fn args_of<'a>(b: &mut Builder<'a>, listed: Option<&'a Expression<'a>>) -> R<Operand> {
    let want = Ty::Array(Arc::new(Ty::Str));
    Ok(match listed {
        Some(e) => {
            let (rv, t, r) = b.expr_as(e, &want, Repr::F64)?;
            b.materialise(rv, t, r)
        }
        None => {
            let rv = RValue::Array { elem: Ty::Str, elem_repr: Repr::F64, items: Vec::new(), on_stack: false };
            b.into_temp(rv, want, Repr::F64)
        }
    })
}

/// `spawnSync(file, args, options)`, which is `execFileSync`'s run answered as
/// a record: the routes `stdio` names, and both tables the runtime needs, the
/// record's and its `output` list's.
pub fn spawn_sync<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let file = arg_as(b, &cx, 0, &Ty::Str, "`spawnSync` needs a file to run")?;
    let opts = options_of(b, &cx);
    let listed = cx
        .call
        .arguments
        .get(1)
        .and_then(|a| a.as_expression())
        .filter(|e| opts.is_none_or(|o| !std::ptr::eq(*e, o)));
    let args = args_of(b, listed)?;
    let mut stdio = 0;
    let (cwd, input) = cwd_and_input(b, &cx, opts, Some(&mut stdio))?;
    let Ty::Shape(i) = cx.ty.inner() else {
        return err(b.file, cx.span, format!("`spawnSync` answers a record, and this is a `{}`", cx.ty));
    };
    let item = b.a.shapes[*i as usize].fields.iter().find(|f| f.name == "output").and_then(|f| match f.ty.inner() {
        Ty::Array(e) => Some((**e).clone()),
        _ => None,
    });
    let Some(item) = item else {
        return err(b.file, cx.span, "`spawnSync`'s record has no `output` list");
    };
    let name = if matches!(item.inner(), Ty::Str) { "ts_spawn_sync_text" } else { "ts_spawn_sync" };
    let ops = Operand::Const(Const::ElemOps(cx.ty.inner().clone()));
    let item_ops = Operand::Const(Const::ElemOps(item));
    let stdio = Operand::Const(Const::Int(stdio));
    let rv = b.rt_call(name, vec![file, args, cwd, input, stdio, ops, item_ops], cx.ty.clone(), Repr::F64);
    Ok((rv, cx.ty, Repr::F64))
}

/// `exec(command, callback)` and `execFile(file, args, callback)`, which hold
/// the callback until the run finishes rather than answering a promise.
///
/// Node
/// hands it the error and both outputs at once, which is not a shape a settled
/// promise has.
pub fn exec<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let command = arg_as(b, &cx, 0, &Ty::Str, "`exec` needs a command")?;
    // The options sit between the command and the callback, which is the shape
    // `crate::api::param_at` is for: the callback is last either way, so it is
    // the middle slot that goes when there are two arguments rather than three.
    let opts = (cx.call.arguments.len() > 2)
        .then(|| cx.call.arguments.get(1).and_then(|a| a.as_expression()))
        .flatten();
    let (cwd, input) = cwd_and_input(b, &cx, opts, None)?;
    let cb = callback_of(b, &cx, cx.call.arguments.len() - 1)?;
    let call = b.rt_call(
        "ts_exec_async",
        vec![command, cwd, input, cb],
        Ty::Void,
        Repr::Int,
    );
    b.emit(StmtKind::Eval(call));
    Ok((RValue::Use(Operand::Const(Const::Undef)), Ty::Void, Repr::Int))
}

pub fn exec_file<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let file = arg_as(b, &cx, 0, &Ty::Str, "`execFile` needs a file to run")?;
    let want = Ty::Array(Arc::new(Ty::Str));
    let args = arg_as(b, &cx, 1, &want, "`execFile` needs its arguments")?;
    let opts = (cx.call.arguments.len() > 3)
        .then(|| cx.call.arguments.get(2).and_then(|a| a.as_expression()))
        .flatten();
    let (cwd, input) = cwd_and_input(b, &cx, opts, None)?;
    let cb = callback_of(b, &cx, cx.call.arguments.len() - 1)?;
    let call = b.rt_call(
        "ts_exec_file_async",
        vec![file, args, cwd, input, cb],
        Ty::Void,
        Repr::Int,
    );
    b.emit(StmtKind::Eval(call));
    Ok((RValue::Use(Operand::Const(Const::Undef)), Ty::Void, Repr::Int))
}

fn arg_as<'a>(
    b: &mut Builder<'a>,
    cx: &Cx<'a>,
    i: usize,
    want: &Ty,
    missing: &str,
) -> R<Operand> {
    let Some(e) = cx.call.arguments.get(i).and_then(|a| a.as_expression()) else {
        return err(b.file, cx.span, missing);
    };
    let (rv, t, r) = b.expr_as(e, want, Repr::F64)?;
    Ok(b.materialise(rv, t, r))
}

/// The callback, typed against what its member declares it takes so that a
/// lambda written at the call has parameters at all.
fn callback_of<'a>(b: &mut Builder<'a>, cx: &Cx<'a>, i: usize) -> R<Operand> {
    // The declared last parameter and not the one at this index: with the
    // options left out the callback has moved up a slot, and what it is
    // declared as has not changed.
    let want = (cx.member.params)(&Ty::Void).last().cloned().unwrap_or(Ty::Void);
    arg_as(b, cx, i, &want, "`exec` needs a callback")
}

/// `spawn(file, args, options)`, which answers a `ChildProcess` rather than
/// what the child wrote.
pub fn spawn<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let file = arg_as(b, &cx, 0, &Ty::Str, "`spawn` needs a file to run")?;
    let want = Ty::Array(Arc::new(Ty::Str));
    let args = arg_as(b, &cx, 1, &want, "`spawn` needs its arguments")?;
    let Some(options) = spawn_options(b, &cx)? else {
        let rv = b.rt_call("ts_spawn_child", vec![file, args], cx.ty.clone(), Repr::F64);
        return Ok((rv, cx.ty, Repr::F64));
    };
    let SpawnOptions { cwd, env, stdio } = options;
    let stdio = Operand::Const(Const::Int(stdio));
    let rv = b.rt_call("ts_spawn_child_with", vec![file, args, cwd, env, stdio], cx.ty.clone(), Repr::F64);
    Ok((rv, cx.ty, Repr::F64))
}

/// What a `spawn` call's options say: a directory, an environment, and where
/// each of the child's three descriptors goes, two bits apiece in the order
/// the runtime reads them.
struct SpawnOptions {
    cwd: Operand,
    env: Operand,
    stdio: i64,
}

/// Where one of `stdio`'s strings sends a descriptor.
fn stdio_route(name: &str) -> Option<i64> {
    match name {
        "pipe" | "overlapped" => Some(0),
        "inherit" => Some(1),
        "ignore" => Some(2),
        _ => None,
    }
}

/// `spawn`'s options, each it builds read and each it does not refused by
/// name with its own reason. `None` where the call gave none.
fn spawn_options<'a>(b: &mut Builder<'a>, cx: &Cx<'a>) -> R<Option<SpawnOptions>> {
    let Some(e) = cx.call.arguments.get(2).and_then(|a| a.as_expression()) else {
        return Ok(None);
    };
    let Expression::ObjectExpression(o) = e.without_parentheses() else {
        return err(b.file, cx.span, "`spawn`'s options have to be written out here");
    };
    let mut out = SpawnOptions { cwd: Operand::Const(Const::Undef), env: Operand::Const(Const::Undef), stdio: 0 };
    for p in &o.properties {
        let ObjectPropertyKind::ObjectProperty(p) = p else {
            return err(b.file, cx.span, "`spawn` options take no spread");
        };
        let Some(name) = crate::infer::prop_name(&p.key) else {
            return err(b.file, cx.span, "`spawn`'s options have to be written out here");
        };
        let why = match name.as_str() {
            "cwd" => {
                let (rv, t, r) = b.expr_as(&p.value, &Ty::Str.opt(), Repr::F64)?;
                out.cwd = b.materialise(rv, t, r);
                continue;
            }
            // `undefined` is the parent's environment, as an absent option is.
            "env" => {
                let record = Ty::Dict(Arc::new(Ty::Str.opt())).opt();
                let (rv, t, r) = b.expr_as(&p.value, &record, Repr::F64)?;
                out.env = b.materialise(rv, t, r);
                continue;
            }
            "stdio" => {
                out.stdio = stdio_bits(b, cx, &p.value)?;
                continue;
            }
            // Two Windows options, which node reads on Windows alone.
            "windowsVerbatimArguments" | "windowsHide" => {
                let (rv, t, r) = b.expr(&p.value)?;
                b.materialise(rv, t, r);
                continue;
            }
            "shell" => {
                "a command line rather than an argument list, which is `execSync`: \
                 the two are separate members here and not a flag"
            }
            "detached" | "uid" | "gid" => {
                "a session and a set of credentials, which `posix_spawn` sets \
                 through an attribute this does not build"
            }
            "signal" | "timeout" | "killSignal" => {
                "a deadline and what enforces it, which is a timer over a child \
                 and `kill` is what a program has instead"
            }
            "argv0" | "serialization" => {
                "a name the child sees for itself and an IPC encoding, neither \
                 of which this opens"
            }
            other => return err(b.file, cx.span, format!("`spawn` has no `{other}` option")),
        };
        return err(b.file, cx.span, format!("`spawn`'s `{name}` is {why}, and is not built"));
    }
    Ok(Some(out))
}

/// `stdio`'s routes, two bits a descriptor with the first lowest: one string
/// for all three, or a list of one a descriptor.
fn stdio_bits<'a>(b: &Builder<'a>, cx: &Cx<'a>, value: &'a Expression<'a>) -> R<i64> {
    let what = cx.name();
    let routes: Option<Vec<i64>> = match value.without_parentheses() {
        Expression::StringLiteral(s) => stdio_route(&s.value).map(|r| vec![r; 3]),
        Expression::ArrayExpression(list) if list.elements.len() <= 3 => list
            .elements
            .iter()
            .map(|el| match el.as_expression().map(Expression::without_parentheses) {
                Some(Expression::StringLiteral(s)) => stdio_route(&s.value),
                _ => None,
            })
            .collect(),
        _ => None,
    };
    let Some(routes) = routes else {
        return err(
            b.file,
            cx.span,
            format!(
                "`{what}`'s `stdio` is built as `\"pipe\"`, `\"inherit\"` or `\"ignore\"`, \
                 written out for all three descriptors or a list of them: a stream, a \
                 descriptor number and `\"ipc\"` are not built"
            ),
        );
    };
    Ok(routes.iter().enumerate().fold(0, |bits, (fd, route)| bits | (route << (2 * fd))))
}
