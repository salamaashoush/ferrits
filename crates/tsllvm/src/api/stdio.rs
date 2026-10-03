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
        // The callback is called a turn after the write, once the chunk is out.
        opt1 write(Str, (Fn() -> Void)) -> Bool =
            Lower::Rt("ts_stdio_write_then", &[Recv, At(0), AtOr(1, Lit::Undef)]);
        fn on(Str, Str) -> Self = Lower::Custom(crate::build::lower::event::on);
        fn once(Str, Str) -> Self = Lower::Custom(crate::build::lower::event::on);
        fn off(Str, Str) -> Self = Lower::Custom(crate::build::lower::event::on);

        // A number on the three standard streams and *absent* on one a program
        // opened for itself, which is node's own shape rather than a choice
        // here: its `tty.WriteStream` is a `net.Socket` underneath and carries
        // no `fd` at all, while `process.stdout.fd` is 1.
        prop fd() -> (Opt<Num>) = Lower::Rt("ts_stdio_fd", &[Recv]);

        // `[columns, rows]`, which node answers as a plain array of two.
        fn getWindowSize() -> [Num] =
            Lower::Custom(crate::build::lower::stdio::window_size);

        // The four cursor movements, which node puts on the stream as well as
        // on `node:readline`. The same helpers either way, so the two spellings
        // cannot come to write different escape sequences. Each answers `true`,
        // as node's do: the write has already happened by the time it returns.
        opt1 cursorTo(Num, Num) -> Bool =
            Lower::Custom(crate::build::lower::stdio::cursor);
        fn moveCursor(Num, Num) -> Bool =
            Lower::Custom(crate::build::lower::stdio::cursor);
        opt0 clearLine(Num) -> Bool =
            Lower::Custom(crate::build::lower::stdio::cursor);
        fn clearScreenDown() -> Bool =
            Lower::Custom(crate::build::lower::stdio::cursor);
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

        // Raw mode: every key as it is typed, with no line editing, no echo
        // and no signal characters.
        //
        // On this one surface rather than on a `ReadStream` of its own, which
        // is a surface excess the contract allows and a builtin type it does
        // not need: the two would be the same object under two names, the same
        // counting pair and the same five exhaustive matches, and what the
        // second buys is that `process.stdout.setRawMode` does not compile.
        // It means the same thing on either descriptor, both being the tty.
        //
        // A stream that turned it on puts it back when it is released, because
        // the state belongs to the terminal: a program that exits without doing
        // so leaves a shell that echoes nothing.
        fn setRawMode(Bool) -> Self = Lower::Rt("ts_stdio_set_raw", &[Recv, At(0)]);
        // `false` on a terminal not in raw mode and absent otherwise, which is
        // the shape `isTTY` has and for the same reason.
        prop isRaw() -> (Opt<Bool>) = Lower::Rt("ts_stdio_is_raw", &[Recv]);

        // There is nothing to close: a standard descriptor outlives the
        // program's interest in it and node's cannot be closed either. What
        // this does is make sure everything written has gone.
        fn end() -> Void = Lower::Rt("ts_stdio_end", &[Recv]);
    }
}
