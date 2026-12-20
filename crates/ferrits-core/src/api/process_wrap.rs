//! node's `internalBinding("process_wrap")`.
//!
//! `lib/node/child_process.ts` writes `ChildProcess` over it as node's
//! `internal/child_process.js` does: a handle made with the one function a
//! child's exit is handed to, then told to spawn. Nothing outside `lib/` can
//! name it.

use super::*;

members! {
    "ferrits:internal/process_wrap" {
        // `new Process()` with its `onexit` set, which hears the exit code, or
        // zero and the signal's name.
        fn open((Fn(Num, Str) -> Void)) -> Process = Lower::Rt("ts_process_new", &[At(0)]);
        // The number a signal is, from its name or its number, and node's
        // `TypeError` for a name no platform has.
        fn signal(Unknown) -> Num = Lower::Rt("ts_process_signal", &[At(0)]);
    }

    "ProcessHandle.prototype" {
        // `spawn(file, args, cwd, envPairs, hasEnv, stdio, detached)`: zero,
        // or the negative errno node's `spawn` answers. `args` starts with
        // `argv0`, and each of `stdio` is -1 for a pipe, -2 for nowhere, or a
        // descriptor of this process's own.
        fn spawn(Str, [Str], Str, [Str], Bool, [Num], Bool) -> Num = Lower::Rt(
            "ts_process_spawn",
            &[Recv, At(0), At(1), At(2), At(3), At(4), At(5), At(6)],
        );
        // The handle over a piped descriptor, which is handed over once.
        fn stdio(Num) -> StreamWrap = Lower::Rt("ts_process_stdio", &[Recv, At(0)]);
        prop pid() -> Num = Lower::Rt("ts_process_pid", &[Recv]);
        fn kill(Num) -> Num = Lower::Rt("ts_process_kill", &[Recv, At(0)]);
        fn close() -> Void = Lower::Rt("ts_process_close", &[Recv]);
        fn ref() -> Void = Lower::Rt("ts_process_ref", &[Recv]);
        fn unref() -> Void = Lower::Rt("ts_process_unref", &[Recv]);
    }
}
