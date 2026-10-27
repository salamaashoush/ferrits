//! node's `internalBinding("uv")`, for `lib/` code holding a negative errno
//! from a handle: its name, and the `ErrnoException` node's library builds
//! from one. Nothing outside `lib/` can name it.

use super::*;

members! {
    "tsllvm:internal/uv" {
        fn errname(Num) -> Str = Lower::Rt("ts_uv_errname", &[At(0)]);
        // `new ErrnoException(err, syscall, original)`.
        opt1 errnoException(Num, Str, Str) -> Error =
            Lower::Rt("ts_uv_errno_exception", &[At(0), At(1), AtOr(2, S(""))]);
        // A child that never started: `spawn <file> <code>`, with `path` and
        // `spawnargs` on it.
        fn spawnException(Num, Str, [Str]) -> Error =
            Lower::Rt("ts_uv_spawn_exception", &[At(0), At(1), At(2)]);
    }
}
