//! `node:child_process`'s synchronous half, which is what a build script uses.
//!
//! `lib/node/child_process.ts` lays over it: `spawn`, `exec`, `execFile` and
//! `ChildProcess` are the library's, written as node's are over
//! `ferrits:internal/process_wrap`, and every name it does not declare is
//! answered here.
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

        // `spawnSync(file, args, options)`, which answers the whole run as a
        // record rather than raising: `status`, `signal`, `output`, `pid`,
        // `stdout`, `stderr`, and `error` in front of them where the child
        // could not be started. Its options are `execFileSync`'s three and
        // `stdio`.
        opt1 spawnSync(Str, [Str], Opts) -> _ from spawn_sync_ty =
            Lower::Custom(crate::build::lower::child::spawn_sync);

        // `fork(modulePath, args, options)` spawns a module over an IPC channel.
        // Declared beside `process.send` and `process.disconnect`.
        opt1 fork(Str, [Str], Opts) -> Void = Lower::Todo;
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

/// `spawnSync`'s record, whose two outputs follow the encoding the way
/// `execFileSync`'s answer does.
fn spawn_sync_ty(r: &mut dyn Ret) -> Result<Ty, String> {
    match output_ty(r)? {
        Ty::Str => record::ty(r, "SpawnSyncText"),
        _ => record::ty(r, "SpawnSyncBytes"),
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
