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

/// Where one of `stdio`'s strings sends a descriptor.
fn stdio_route(name: &str) -> Option<i64> {
    match name {
        "pipe" | "overlapped" => Some(0),
        "inherit" => Some(1),
        "ignore" => Some(2),
        _ => None,
    }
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
