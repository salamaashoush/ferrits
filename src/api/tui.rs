//! `tsllvm:tui`: the terminal itself.
//!
//! Fifteen helpers over termbox2 and sixteen numbers, and that is the whole of
//! what has to be C. `Block`, `Paragraph`, `List`, `Table`, `Gauge`, `Chart`,
//! `Scrollbar`, the layout solver and the text wrapping are in `lib/tui/`,
//! written in TypeScript and compiled with the program that imports them: a
//! widget tree is monomorphic classes with vtables over reference counting,
//! with no collector to pause a frame, and a line of this table per widget
//! method would have been the alternative.
//!
//! **This is not node's surface**, so nothing here is checked against node and
//! `conformance.sh` cannot see it. `benchmarks/tui/golden.sh` is what stands
//! in: it pins the escape bytes `present` emits, because a renderer that draws
//! the right thing while writing six times the bytes is a regression a screen
//! cannot show you.
//!
//! The names are not termbox's either. `TB_KEY_ARROW_UP` is 0xffe9 and
//! `TB_KEY_CTRL_C` is 3, and a surface that made a program write those would be
//! a C header transcribed into TypeScript. An event carries what node's own
//! `keypress` carries, `"up"` and `"c"` with a modifier bit beside it, and the
//! fifty constants stay in `runtime/tui.c`.

use super::*;

members! {
    "tsllvm:tui" {
        // Raw mode, the alternate screen and truecolor, and the terminal put
        // back however the program leaves: `runtime/tui.c` registers the
        // restore with `atexit`, because a TUI that throws past its own
        // `shutdown` otherwise hands back a tty nobody can type into.
        //
        // Throws where the terminal cannot be opened at all, which is the one
        // failure a program can do something about. An unresolvable `TERM` is
        // not one of them any more; see the NOTICE beside the vendored copy.
        fn init() -> Void = Lower::Rt("ts_tui_init", &[]);
        fn shutdown() -> Void = Lower::Rt("ts_tui_shutdown", &[]);

        // Read rather than stored, because they change under a resize and the
        // event that reports one carries no size: termbox has already updated
        // these by the time it is delivered, which is what node's `resize` on
        // `process.stdout` does too.
        fn width() -> Num = Lower::Rt("ts_tui_width", &[]);
        fn height() -> Num = Lower::Rt("ts_tui_height", &[]);

        fn clear() -> Void = Lower::Rt("ts_tui_clear", &[]);

        // One cell, holding one grapheme cluster: `setCell(x, y, "é", fg, bg)`
        // is one cell however many codepoints that took. Drawing outside the
        // screen is clipped rather than refused, which is what a list scrolled
        // past its area is.
        fn setCell(Num, Num, Str, Num, Num) -> Void =
            Lower::Rt("ts_tui_set_cell", &[At(0), At(1), At(2), At(3), At(4)]);

        // A run of text in one style, which is what a widget actually emits and
        // is a single pass over the string rather than a call per cell.
        // Answers the columns it took, which is not the length: a CJK glyph is
        // two columns and so is a family emoji.
        //
        // The column budget is what makes a widget's area an area. Without it
        // the caller has to cut the string to a width itself, which is the
        // cluster walk written a second time and somewhere it can disagree
        // with the one that draws.
        opt1 print(Num, Num, Num, Num, Str, Num) -> Num =
            Lower::Rt("ts_tui_print", &[At(0), At(1), At(2), At(3), At(4),
                                        AtOr(5, F(2_147_483_647.0))]);

        // Every cell of a rectangle, in one call. A widget's background, a
        // highlighted row and a gauge's bar are all this, and one call per cell
        // across the boundary is what they cost otherwise: 1920 of them for an
        // 80x24 background, each decoding the same string again.
        fn fillRect(Num, Num, Num, Num, Str, Num, Num) -> Void =
            Lower::Rt("ts_tui_fill_rect",
                      &[At(0), At(1), At(2), At(3), At(4), At(5), At(6)]);

        // The style of a rectangle, changed without touching what is in it.
        //
        // What layering amounts to in a terminal: there is no transparency and
        // no compositor, so a popup is drawn after what it covers and a modal
        // that wants the screen behind it to recede has to restyle cells whose
        // characters it does not know and must not lose. `addFg` is or-ed into
        // each foreground, which adds an attribute such as dim without
        // replacing the colour.
        opt2 restyle(Num, Num, Num, Num, Num, Num) -> Void =
            Lower::Rt("ts_tui_restyle",
                      &[At(0), At(1), At(2), At(3), AtOr(4, F(0.0)),
                        AtOr(5, F(0.0)), Have(5)]);

        // One cell from a codepoint. What a braille canvas draws with:
        // `String.fromCodePoint` per cell is an allocation per cell per frame,
        // and the string is decoded straight back to the number it came from.
        fn setCellCode(Num, Num, Num, Num, Num) -> Void =
            Lower::Rt("ts_tui_set_cell_code",
                      &[At(0), At(1), At(2), At(3), At(4)]);

        // The columns a string would take, from the same walk. A second width
        // table on the TypeScript side is one that can disagree with the
        // renderer about where a glyph ends, and every wide character in the
        // layout would then be off by one.
        fn widthOf(Str) -> Num = Lower::Rt("ts_tui_width_of", &[At(0)]);

        // The same walk, as the pieces rather than the total. What editing a
        // line of text moves over: backspace by codepoint takes one person off
        // a family emoji and leaves a bare accent behind an `é`.
        fn graphemes(Str) -> [Str] = Lower::Rt("ts_tui_graphemes", &[At(0), Ops]);

        // The diff against what is on the screen, and the bytes for it. This is
        // the whole of the frame's cost: 107 bytes for a one-row change, which
        // is one SGR, one cursor move and the text.
        fn present() -> Void = Lower::Rt("ts_tui_present", &[]);
        // Throw the front buffer away, so the next `present` writes every cell.
        // What a program calls when something else has written to the terminal.
        fn invalidate() -> Void = Lower::Rt("ts_tui_invalidate", &[]);

        fn setOutputMode(OutputMode) -> Void =
            Lower::Rt("ts_tui_set_output_mode", &[At(0)]);
        // `"esc"` reports a lone escape as itself and `"alt"` folds it into the
        // next key as a modifier, which is the choice every terminal program
        // makes and neither answer is right for both.
        // `"click"` is a button going down, going up, and moving while held;
        // `"hover"` adds motion with no button, which the terminal only sends
        // when it is asked and which nothing but this turns back off.
        opt1 setInputMode(InputMode, MouseMode) -> Void =
            Lower::Rt("ts_tui_set_input_mode", &[At(0), AtOr(1, S("off"))]);

        fn setCursor(Num, Num) -> Void = Lower::Rt("ts_tui_set_cursor", &[At(0), At(1)]);
        fn hideCursor() -> Void = Lower::Rt("ts_tui_hide_cursor", &[]);
        // The shape of the cursor, which termbox does not model: it has one
        // cursor and no opinion about what it looks like. A modal editor needs
        // it, because the shape is how a person tells insert from normal
        // without reading a status line. Put back on the way out, and only
        // where a program asked for one at all.
        fn setCursorStyle(CursorStyle) -> Void =
            Lower::Rt("ts_tui_set_cursor_style", &[At(0)]);

        // Blocks until something arrives. A TUI's loop is render, present,
        // wait, which is what this is; `peekEvent` is the same question with a
        // deadline, for a program with its own work to do between frames.
        fn pollEvent() -> _ from event_ty = Lower::Rt("ts_tui_poll_event", &[Ops]);
        // `undefined` where the time ran out, which is the answer and not a
        // failure.
        fn peekEvent(Num) -> _ from maybe_event_ty =
            Lower::Rt("ts_tui_peek_event", &[At(0), Ops]);

        // The style bits, which sit above the 24 bits of colour in the same
        // number: `0xff8800 | STYLE_BOLD` is one argument and not two.
        // `runtime/tui.c` holds the same numbers under a `static_assert`, so a
        // termbox upgrade that moves one fails the build rather than the
        // rendering.
        prop STYLE_BOLD() -> Num = Lower::Const(I(0x0100_0000));
        prop STYLE_UNDERLINE() -> Num = Lower::Const(I(0x0200_0000));
        prop STYLE_REVERSE() -> Num = Lower::Const(I(0x0400_0000));
        prop STYLE_ITALIC() -> Num = Lower::Const(I(0x0800_0000));
        prop STYLE_BLINK() -> Num = Lower::Const(I(0x1000_0000));
        prop STYLE_BRIGHT() -> Num = Lower::Const(I(0x4000_0000));
        prop STYLE_DIM() -> Num = Lower::Const(I(0x8000_0000));
        prop STYLE_STRIKEOUT() -> Num = Lower::Const(I(0x1_0000_0000));
        prop STYLE_UNDERLINE_2() -> Num = Lower::Const(I(0x2_0000_0000));
        prop STYLE_OVERLINE() -> Num = Lower::Const(I(0x4_0000_0000));
        prop STYLE_INVISIBLE() -> Num = Lower::Const(I(0x8_0000_0000));

        // Zero is the terminal's own colour rather than black, which is what
        // lets a program leave the background alone. Black is this, and it is
        // the one colour that needs a name.
        prop COLOR_BLACK() -> Num = Lower::Const(I(0x2000_0000));

        // What an event's `mods` holds. `MOD_MOTION` is a mouse that moved with
        // a button down, which is a drag.
        prop MOD_ALT() -> Num = Lower::Const(I(1));
        prop MOD_CTRL() -> Num = Lower::Const(I(2));
        prop MOD_SHIFT() -> Num = Lower::Const(I(4));
        prop MOD_MOTION() -> Num = Lower::Const(I(8));
    }
}

/// What `pollEvent` answers, and what `peekEvent` answers or leaves out.
///
/// A record rather than a type of its own: the fields are the same for every
/// program, so the layout is known before any of them is read and the runtime
/// writes one with `ts_alloc` and seven stores. `src/api/record.rs` has the
/// list and the condition that makes it sound.
fn event_ty(r: &mut dyn Ret) -> Result<Ty, String> {
    record::ty(r, "TuiEvent")
}

fn maybe_event_ty(r: &mut dyn Ret) -> Result<Ty, String> {
    Ok(record::ty(r, "TuiEvent")?.opt())
}
