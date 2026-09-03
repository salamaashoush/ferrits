//! `node:child_process`, whose synchronous half is what a build script uses.
//!
//! `execSync` runs a command line through `/bin/sh` and `execFileSync` runs a
//! file with its arguments and no shell between. The difference matters: a
//! value from outside the program becomes a second command in the first and
//! cannot in the second, so a program with a path or a name in hand should
//! reach for `execFileSync`.
//!
//! Both answer what the child wrote to its standard output, as a `Buffer` or
//! as a string where an encoding was written, which is the same rule
//! `readFileSync` follows and for the same reason: the result type is decided
//! at the call.
//!
//! The child's standard error is forwarded as it arrives and kept as well,
//! which is node's shape: a script sees the diagnostics as they happen and the
//! message a failure throws carries them.
//!
//! **What a failure does not carry is `status`.** Node hangs the exit code,
//! the output and the signal on the error it throws; there is one `Error`
//! class here and it has `message` and `name`, so a program reading `e.status`
//! is a compile error naming the property rather than a wrong answer. The
//! message is node's, word for word, which is what a program printing one
//! sees. `ROADMAP.md` records this beside `JSON.parse`'s lost `cause`, which
//! is the same choice.

use super::*;

members! {
    "child_process" {
        // The two that are built. Their options are `cwd`, `encoding` and
        // `input`; everything else node takes is refused by name with its own
        // reason in `src/build/lower/child.rs`.
        opt1 execSync(Str, Opts) -> _ from output_ty =
            Lower::Custom(crate::build::lower::child::exec_sync);
        // `execFileSync(file, args, options)`. Node also takes
        // `execFileSync(file, options)` with no arguments at all; the two are
        // one name at two arities with the options in two positions, which a
        // parameter list cannot say, so the rule and the lowering both look at
        // which of the two was written rather than at its index.
        opt1 execFileSync(Str, [Str], Opts) -> _ from output_ty =
            Lower::Custom(crate::build::lower::child::exec_file_sync);

        // Declared and not built, each for a reason that is not effort.
        //
        // `spawnSync` answers `{ status, signal, output, pid, stdout, stderr }`
        // and, where the child could not be started at all, an `error` in
        // front of those six. A record here has one field set and one order,
        // so it would answer a key node's does not have on every successful
        // call and print it: `Object.keys` and `console.log` both show it.
        // That is what `getUnpackedSettings` is refused for one file over.
        rest spawnSync() -> Str = Lower::Todo;
        // The buffered asynchronous two: the same run on a pool thread with
        // the outcome handed to a callback rather than raised.
        //
        // Node's shape here differs from the synchronous one in three ways,
        // each measured: the callback is handed `(error, stdout, stderr)` and
        // gets all three even where the command failed, both outputs are
        // strings by default where `execSync` answers a `Buffer`, and the
        // standard error is captured without also being forwarded.
        //
        // The options are not declared, for the reason `fs`'s callback forms
        // give: node puts the callback last, so `exec(cmd, options, cb)` and
        // `exec(cmd, cb)` are one name at two arities with the callback in two
        // positions. `execSync` takes them.
        //
        // Node answers a `ChildProcess` from both and this answers nothing, so
        // `const p = exec(...)` is a compile error naming it rather than a
        // handle that does not work: the object is an emitter over a child
        // whose exit is an event, which is `spawn` below.
        fn exec(Str, (Fn((Null<Error>), Str, Str) -> Void)) -> Void =
            Lower::Custom(crate::build::lower::child::exec);
        fn execFile(Str, [Str], (Fn((Null<Error>), Str, Str) -> Void)) -> Void =
            Lower::Custom(crate::build::lower::child::exec_file);

        // The streaming one, which answers a `ChildProcess`: an emitter whose
        // `stdout` and `stderr` are `Readable`s and whose `stdin` is a
        // `Writable`. The streams exist; what does not is a child whose exit
        // arrives as an event. `pidfd_open` into the poller is that on Linux
        // and `EVFILT_PROC` is on Darwin, which the poller abstracts
        // descriptors rather than processes for, and a pipe-backed source is a
        // second kind beside the file one in `runtime/nodestream.c`.
        rest spawn() -> Str = Lower::Todo;
    }
}

/// A `Buffer` where no encoding was written and a string where one was, which
/// is `readFileSync`'s rule over an option rather than an argument.
///
/// Which argument carries the options is what the call wrote rather than a
/// position: `execFileSync(file, args, options)` and
/// `execFileSync(file, options)` are both node's.
fn output_ty(r: &mut dyn Ret) -> Result<Ty, String> {
    let at = options_at(r);
    match at.and_then(|i| r.written_opt(i, "encoding")) {
        None => Ok(Ty::TypedArray(crate::ty::Prim::U8B)),
        Some(e) if e == "buffer" => Ok(Ty::TypedArray(crate::ty::Prim::U8B)),
        Some(e) if UTF8.contains(&e.as_str()) => Ok(Ty::Str),
        Some(other) => Err(format!(
            "`{other}` is not an encoding this runs a command with; it takes \
             `utf8` for text and nothing at all for bytes"
        )),
    }
}

/// The encodings that mean UTF-8, which are the ones node's own list spells
/// for the same bytes.
const UTF8: [&str; 3] = ["utf8", "utf-8", "UTF-8"];

/// Which argument the options were written at, or `None` where none were: the
/// last one, where it is an object rather than the argument list.
fn options_at(r: &mut dyn Ret) -> Option<usize> {
    let args = r.args();
    for i in (1..args.len()).rev() {
        if !matches!(args[i].inner(), Ty::Array(_)) {
            return Some(i);
        }
    }
    None
}
