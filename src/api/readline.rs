//! `node:readline` and `node:readline/promises`.
//!
//! Two modules over one interface. What differs is `question`: the callback
//! module hands the answer to a function and the promises module answers a
//! promise, and node ships both because the second was added later. Every
//! other member is shared, so both surfaces name the same helpers.
//!
//! An interface is not an `EventEmitter` here. What node's is used for is
//! `for await (const line of rl)`, `await rl.question(...)` and
//! `rl.on("line", ...)`, and all three are declared: the first two are the
//! same promise-per-step pair a `ReadableStream` answers, so the loop that
//! walks one walks this.

use super::*;

members! {
    "readline" {
        // The options bag is read at the call rather than lowered as a value:
        // `input` and `output` are streams and the rest select behaviour.
        opt0 createInterface(Opts) -> _ from options_ty =
            Lower::Custom(crate::build::lower::readline::create);

        // The cursor moves, which node puts on the module rather than on the
        // interface. Each writes nothing where the destination is not a
        // terminal, which is node's own check.
        opt1 cursorTo(Stdio, Num, Num) -> Void =
            Lower::Rt("ts_readline_cursor_to", &[At(0), At(1), AtOr(2, F(0.0)), Have(2)]);
        fn moveCursor(Stdio, Num, Num) -> Void =
            Lower::Rt("ts_readline_move_cursor", &[At(0), At(1), At(2)]);
        opt1 clearLine(Stdio, Num) -> Void =
            Lower::Rt("ts_readline_clear_line", &[At(0), AtOr(1, F(0.0))]);
        fn clearScreenDown(Stdio) -> Void =
            Lower::Rt("ts_readline_clear_screen_down", &[At(0)]);

        // Declared and not built. Keypress events need the terminal put in raw
        // mode and an escape-sequence decoder, which is a second parser beside
        // the one `src/regex/` already is; nothing here reads keys yet.
        fn emitKeypressEvents(Stdio, Readline) -> Void = Lower::Todo;
    }

    "readline/promises" {
        opt0 createInterface(Opts) -> _ from options_ty =
            Lower::Custom(crate::build::lower::readline::create);
        opt1 cursorTo(Stdio, Num, Num) -> Void =
            Lower::Rt("ts_readline_cursor_to", &[At(0), At(1), AtOr(2, F(0.0)), Have(2)]);
        fn moveCursor(Stdio, Num, Num) -> Void =
            Lower::Rt("ts_readline_move_cursor", &[At(0), At(1), At(2)]);
        opt1 clearLine(Stdio, Num) -> Void =
            Lower::Rt("ts_readline_clear_line", &[At(0), AtOr(1, F(0.0))]);
        fn clearScreenDown(Stdio) -> Void =
            Lower::Rt("ts_readline_clear_screen_down", &[At(0)]);
    }

    "Interface.prototype" {
        // The promises module's shape, which is the one a program that uses
        // `await` writes. The callback module's `question(query, cb)` is the
        // same helper with the answer delivered a different way, and taking
        // both spellings on one surface would need a parameter that is either
        // a callback or absent; `readline/promises` is what node says to use.
        fn question(Str) -> (Promise<Str>) =
            Lower::Rt("ts_readline_question", &[Recv, At(0)]);
        fn close() -> Void = Lower::Rt("ts_readline_close", &[Recv]);
        fn pause() -> Void = Lower::Rt("ts_readline_pause", &[Recv]);
        fn resume() -> Void = Lower::Rt("ts_readline_resume", &[Recv]);
        // node takes a `preserveCursor` flag, which only matters where the
        // interface is redrawing a line it is editing, and this one is not.
        opt0 prompt(Bool) -> Void = Lower::Rt("ts_readline_prompt", &[Recv]);
        fn setPrompt(Str) -> Void = Lower::Rt("ts_readline_set_prompt", &[Recv, At(0)]);
        fn getPrompt() -> Str = Lower::Rt("ts_readline_get_prompt", &[Recv]);
        fn write(Str) -> Void = Lower::Rt("ts_readline_write", &[Recv, At(0)]);

        // The five spellings of the three registrations, as every other
        // emitter here declares them: `addListener` is `on` and
        // `removeListener` is `off`, which node documents as aliases.
        fn on(Str, Str) -> Self = Lower::Custom(crate::build::lower::event::on);
        fn once(Str, Str) -> Self = Lower::Custom(crate::build::lower::event::on);
        fn off(Str, Str) -> Self = Lower::Custom(crate::build::lower::event::on);
        fn addListener(Str, Str) -> Self = Lower::Custom(crate::build::lower::event::on);
        fn removeListener(Str, Str) -> Self = Lower::Custom(crate::build::lower::event::on);

        // Declared and not built. `line` and `cursor` describe a line being
        // edited, which needs the terminal in raw mode; the interface here
        // reads whole lines from the descriptor.
        prop line() -> Str = Lower::Todo;
        prop cursor() -> Num = Lower::Todo;
    }
}

/// The options bag, checked by a rule because the declared parameter cannot
/// say what it is: `input` and `output` are streams, which is a type, and the
/// rest select behaviour. `Opts` alone would have compared an object holding
/// a `WriteStream` against `unknown` and refused it.
fn options_ty(r: &mut dyn Ret) -> Result<Ty, String> {
    let Some(arg) = r.args().first().cloned() else {
        return Err("`createInterface` needs an `input` to read from".into());
    };
    let Ty::Shape(i) = arg.inner() else {
        return Err(format!(
            "`createInterface` takes its options as an object, and this is a `{arg}`"
        ));
    };
    let fields = r.fields_of(*i);
    if !fields.iter().any(|f| f.name == "input") {
        return Err("`createInterface` needs an `input` to read from".into());
    }
    for f in fields {
        let want = match f.name.as_str() {
            "input" | "output" => Ty::Stdio,
            "terminal" => Ty::Bool,
            "prompt" => Ty::Str,
            other => {
                return Err(format!(
                    "`createInterface` here reads `input`, `output`, `terminal` and \
                     `prompt`, and this object has a `{other}`"
                ))
            }
        };
        if f.ty.inner() != &want {
            return Err(format!(
                "`createInterface`'s `{}` has to be a `{want}`, and this is a `{}`",
                f.name, f.ty
            ));
        }
    }
    Ok(Ty::Readline)
}
