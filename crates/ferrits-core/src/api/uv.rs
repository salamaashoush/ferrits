//! node's `internalBinding("uv")`, for `lib/` code holding a negative errno
//! from a handle: its name, and the `ErrnoException` node's library builds
//! from one. Nothing outside `lib/` can name it.

use super::*;

members! {
    "ferrits:internal/uv" {
        fn errname(Num) -> Str = Lower::Rt("ts_uv_errname", &[At(0)]);
        // `new ErrnoException(err, syscall, original)`.
        opt1 errnoException(Num, Str, Str) -> Error =
            Lower::Rt("ts_uv_errno_exception", &[At(0), At(1), AtOr(2, S(""))]);
        // `new ExceptionWithHostPort(err, syscall, address, port, additional)`
        // and `new UVExceptionWithHostPort(err, syscall, address, port)`.
        opt4 exceptionWithHostPort(Num, Str, Str, Num, Str) -> Error =
            Lower::Rt("ts_uv_exception_with_host_port", &[At(0), At(1), At(2), At(3), AtOr(4, S(""))]);
        fn uvExceptionWithHostPort(Num, Str, Str, Num) -> Error =
            Lower::Rt("ts_uv_uv_exception_with_host_port", &[At(0), At(1), At(2), At(3)]);
        // A child that never started: `spawn <file> <code>`, with `path` and
        // `spawnargs` on it.
        fn spawnException(Num, Str, [Str]) -> Error =
            Lower::Rt("ts_uv_spawn_exception", &[At(0), At(1), At(2)]);
        // Coarse monotonic loop-turn clock in milliseconds (`uv_now`).
        fn now() -> Num = Lower::Rt("ts_uv_now", &[]);
    }
}
