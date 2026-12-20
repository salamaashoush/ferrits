//! `ferrits:pty`: a pseudoterminal, and a child on the other end of it.
//!
//! **node has no surface for this**, which is why it is a `ferrits:` name and
//! not an addition to `child_process`. What it exists for is a terminal pane
//! inside a TUI: a shell needs a controlling terminal or it will not run its
//! job control, will not draw a prompt and will answer `isatty` with a no.
//!
//! Seven helpers and no class. A session is a descriptor and a process id,
//! which are two numbers, and a type of its own would be a row in
//! `ty::BUILTINS` and five exhaustive matches to carry a pair a record already
//! holds. What is above this is `lib/@ferrits/tui/vt.ts`, which turns the bytes the
//! child writes into cells; that is TypeScript for the same reason the widgets
//! are.

use super::*;

members! {
    "ferrits:pty" {
        // A child on a new pseudoterminal, sized before it starts: a shell
        // that drew its prompt at 80 columns and was told the real width
        // afterwards has already drawn it in the wrong place.
        //
        // `TERM` is the child's and not this program's. It defaults to
        // `xterm-256color` because that is what `vt.ts` implements; handing a
        // child a name for a terminal nothing here parses would have it emit
        // sequences the pane then draws as text.
        opt1 open(Str, ([Str]), Num, Num, Str) -> _ from session_ty =
            Lower::Rt("ts_pty_open",
                      &[At(0), AtOr(1, Lit::Undef), AtOr(2, F(24.0)), AtOr(3, F(80.0)),
                        AtOr(4, S("xterm-256color")), Ops]);

        // Whatever has arrived, or the empty string, which means "nothing yet"
        // and never "gone": `alive` is the other question and conflating the
        // two makes a quiet shell look dead.
        //
        // The master is non-blocking, so this is what a render loop asks
        // between frames rather than something it waits on.
        fn read(Num) -> Str = Lower::Rt("ts_pty_read", &[At(0)]);

        // Answers the bytes taken, which is not always all of them: a child
        // that has stopped reading fills its buffer, and a caller that ignored
        // the answer would drop what it typed without saying so.
        fn write(Num, Str) -> Num = Lower::Rt("ts_pty_write", &[At(0), At(1)]);

        // `SIGWINCH` to the child, which is the only way a shell learns to
        // draw its prompt at a new width.
        fn resize(Num, Num, Num) -> Void =
            Lower::Rt("ts_pty_resize", &[At(0), At(1), At(2)]);

        // Whether the child is still there, and the call that reaps it when it
        // is not: a pane opened and closed a hundred times is a hundred
        // zombies otherwise.
        fn alive(Num) -> Bool = Lower::Rt("ts_pty_alive", &[At(0)]);

        fn signal(Num, Num) -> Void = Lower::Rt("ts_pty_signal", &[At(0), At(1)]);

        // The descriptor closed and the child hung up. `SIGHUP` and not
        // `SIGKILL`, because closing the master already sends a hangup and a
        // shell that gets one runs its exit traps.
        fn close(Num, Num) -> Void = Lower::Rt("ts_pty_close", &[At(0), At(1)]);
    }
}

/// What `open` answers: the descriptor to read and write, and the child to
/// watch. A record rather than a type of its own, for the reason at the top.
fn session_ty(r: &mut dyn Ret) -> Result<Ty, String> {
    record::ty(r, "PtySession")
}
