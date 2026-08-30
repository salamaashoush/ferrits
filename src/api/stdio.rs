//! The standard descriptors, as `process.stdout`, `process.stderr` and
//! `process.stdin`.
//!
//! One surface for all three, where node has three classes chosen by what the
//! descriptor is connected to. The properties only a terminal's stream carries
//! answer `undefined` otherwise, which is what reading them through a pipe
//! does in node: `isTTY` is not `false` there, it is absent.

use super::*;

members! {
    "WriteStream.prototype" {
        // The answer is whether the caller may keep writing without waiting
        // for `drain`, and here it always may: the write has happened by the
        // time this returns, which is what node does on POSIX.
        fn write(Str) -> Bool = Lower::Rt("ts_stdio_write", &[Recv, At(0)]);

        prop fd() -> Num = Lower::Rt("ts_stdio_fd", &[Recv]);
        // `true` on a terminal and absent otherwise, which is why it is
        // optional. `@types/node` calls it `boolean`, and that is wrong about
        // the runtime rather than about this.
        prop isTTY() -> (Opt<Bool>) = Lower::Rt("ts_stdio_is_tty", &[Recv]);
        prop columns() -> (Opt<Num>) = Lower::Rt("ts_stdio_columns", &[Recv]);
        prop rows() -> (Opt<Num>) = Lower::Rt("ts_stdio_rows", &[Recv]);

        // How many bits of colour the destination takes, which node answers
        // from `FORCE_COLOR` and `NO_COLOR` before it answers from the
        // terminal.
        fn getColorDepth() -> Num = Lower::Rt("ts_stdio_color_depth", &[Recv]);
        opt0 hasColors(Num) -> Bool =
            Lower::Rt("ts_stdio_has_colors", &[Recv, AtOr(0, F(16.0))]);

        // There is nothing to close: a standard descriptor outlives the
        // program's interest in it and node's cannot be closed either. What
        // this does is make sure everything written has gone.
        fn end() -> Void = Lower::Rt("ts_stdio_end", &[Recv]);
    }
}
