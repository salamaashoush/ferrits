//! `readline.createInterface`, whose options are read at the call.

use super::super::*;
use super::Cx;

/// `createInterface({ input, output, terminal, prompt })`.
///
/// The options are read here rather than lowered as a value, for the reason
/// every other options bag in this table is: a shape is interned per program
/// and the table has no way to spell one, and what the runtime needs is four
/// arguments. A key the interface does not have is an error naming it, which
/// is what stops `{ termnal: true }` being accepted and ignored.
pub fn create<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let arg = cx.call.arguments.first().and_then(|a| a.as_expression());
    let Some(Expression::ObjectExpression(o)) = arg else {
        return err(
            b.file,
            cx.span,
            "`createInterface` takes its options written out at the call, as \
             `{ input: process.stdin, output: process.stdout }`",
        );
    };
    let mut input = None;
    let mut output = None;
    let mut prompt = None;
    let mut terminal = None;
    for p in &o.properties {
        let ObjectPropertyKind::ObjectProperty(p) = p else {
            return err(b.file, cx.span, "`createInterface` takes named options, not a spread");
        };
        let Some(name) = p.key.static_name() else {
            return err(b.file, cx.span, "`createInterface`'s option names have to be written out");
        };
        match name.as_ref() {
            "input" => input = Some(&p.value),
            "output" => output = Some(&p.value),
            "prompt" => prompt = Some(&p.value),
            "terminal" => terminal = Some(&p.value),
            // Declared as not read rather than silently ignored. Each of these
            // describes a line being edited in a terminal, which this
            // interface does not do: it reads whole lines off a descriptor.
            "completer" | "historySize" | "history" | "removeHistoryDuplicates"
            | "escapeCodeTimeout" | "tabSize" | "crlfDelay" | "signal" => {
                return err(
                    b.file,
                    cx.span,
                    format!(
                        "`createInterface` here does not read `{name}`: it reads whole \
                         lines off the descriptor rather than editing one"
                    ),
                )
            }
            other => {
                return err(
                    b.file,
                    cx.span,
                    format!("`createInterface` has no option `{other}`"),
                )
            }
        }
    }
    let Some(input) = input else {
        return err(b.file, cx.span, "`createInterface` needs an `input` to read from");
    };
    let (rv, t, r) = b.expr_as(input, &Ty::Stdio, Repr::F64)?;
    let input = b.materialise(rv, t, r);
    let output = match output {
        Some(e) => {
            let (rv, t, r) = b.expr_as(e, &Ty::Stdio, Repr::F64)?;
            b.materialise(rv, t, r)
        }
        // The absent stream, as the null pointer rather than the `null`
        // value: `Const::Null` is a `TsString` with no bytes, which C would
        // read as a stream that is there.
        None => Operand::Const(Const::Undef),
    };
    // `terminal` decides whether the prompt is written at all, and node
    // defaults it to whether the output is a terminal. An expression rather
    // than a literal, so `terminal: interactive` works.
    let terminal = match terminal {
        Some(e) => {
            let (rv, t, r) = b.expr_as(e, &Ty::Bool, Repr::Int)?;
            b.materialise(rv, t, r)
        }
        None => Operand::Const(Const::Bool(true)),
    };
    let prompt = match prompt {
        Some(e) => {
            let (rv, t, r) = b.expr_as(e, &Ty::Str, Repr::F64)?;
            b.materialise(rv, t, r)
        }
        None => Operand::Const(Const::Undef),
    };
    let rv = b.rt_call(
        "ts_readline_new",
        vec![input, output, terminal, prompt],
        Ty::Readline,
        Repr::F64,
    );
    Ok((rv, Ty::Readline, Repr::F64))
}
