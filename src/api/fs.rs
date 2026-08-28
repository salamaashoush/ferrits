//! `node:fs`, the synchronous half.

use super::*;

members! {
    "fs" {
        // Node hands back a Buffer when no encoding is given, and there is no
        // Buffer type here yet, so the encoding is required rather than
        // silently returning something else.
        fn readFileSync(Str, Str) -> Str = Lower::Rt("ts_read_file", &[At(0)]);
        fn writeFileSync(Str, Str) -> Void =
            Lower::Rt("ts_write_file", &[At(0), At(1), Const(B(false))]);
        fn appendFileSync(Str, Str) -> Void =
            Lower::Rt("ts_write_file", &[At(0), At(1), Const(B(true))]);
        fn existsSync(Str) -> Bool = Lower::Rt("ts_exists", &[At(0)]);
        fn readdirSync(Str) -> [Str] = Lower::Rt("ts_readdir", &[At(0)]);
        fn mkdirSync(Str) -> Void = Lower::Rt("ts_mkdir", &[At(0), Const(B(true))]);
        fn unlinkSync(Str) -> Void = Lower::Rt("ts_unlink", &[At(0)]);
        fn rmSync(Str) -> Void = Lower::Rt("ts_unlink", &[At(0)]);
    }
}
