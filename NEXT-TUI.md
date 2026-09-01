# The terminal

`tsllvm:tui` and the widget layer above it. What is built, what was decided and
will not be reopened, and what is left.

## The shape

Three layers, and the boundary between them is the whole design.

**`runtime/vendor/termbox2/`** is somebody else's C, 4321 lines in one header,
MIT. It owns the cell buffer, the diff against what is on the screen, the escape
encoder and the terminal's modes. `runtime/vendor/NOTICE` has the measurements
that chose it and the two patches the vendored copy carries.

**`runtime/tui.c`** is seventeen `ts_tui_*` helpers and nothing above them, each
one line of `src/api/tui.rs`. It is the part that has to be C.

**`lib/tui/`** is TypeScript, compiled with the program that imports it. Every
widget, the layout solver, the text wrapping, the styles and the event shape.

## Decided, and not open

**The widgets are TypeScript.** A widget tree is monomorphic classes with
vtables over reference counting, with no collector to pause a frame, and every
call from a program into a widget is one the optimiser can see through. The
alternative was a line of `src/api/tui.rs` per widget method and a call boundary
in the middle of the render pass. A frame through the whole stack is 17.3 us and
113 bytes at 120x40, against 9.7 us and 107 for the bare C loop underneath it:
the entire widget layer costs eight microseconds and six bytes a frame.

**Nothing above termbox2 holds a cell buffer.** termbox already has one and
diffs it, so a second would be the same bytes copied twice a frame. What
`Surface` adds is the clipping, which is the invariant a buffer was providing
rather than the storage.

**The layout solver is one pass and not cassowary.** A general solver answers a
system where any slot may be expressed in terms of any other and pays a simplex
pass per frame for it. What a terminal layout asks is a total divided once: the
fixed slots take what they want, the weighted ones share the remainder, and the
flexible ones shrink in a fixed order when the sum is too large. One array, no
simplex, exact in cells.

**A `tsllvm:` name has no bare spelling.** node resolves `fs` as well as
`node:fs` because node does, and that is an obligation node's own history
created. Nothing obliges the same of a namespace this project invented, and
taking the bare `tui` would shadow whatever a program already had at `./tui.ts`
or in `node_modules`.

**An event is node's `keypress`, not termbox's numbers.** `TB_KEY_ARROW_UP` is
0xffe9 and `TB_KEY_CTRL_C` is 3, and a surface that made a program write those
would be a C header transcribed into TypeScript. What crosses the boundary is
`"up"` and `"c"` with a modifier bit beside it, and the fifty constants stay in
`runtime/tui.c`.

**termpaint, notcurses and tuibox were measured and rejected.** The NOTICE has
the numbers. Do not reopen it without new ones.

## The traps, each of which cost something

**`TB_OPT_ATTR_W` and `TB_OPT_EGC` are forced in the vendored header itself.**
They used to be the caller's, and a translation unit that set them differently
from the one holding the implementation agreed with it about no structure at
all, silently: `uintattr_t` and two fields of every `struct tb_cell` change
width with the first. Forcing them where both units already look means the
question cannot be asked. Upstream's own `TB_LIB_OPTS` block is what does it.

**A second width table is a second answer.** `widthOf`, the column budget on
`print` and the renderer's own advance all come from `tb_cluster_next`. A
wrapper that measured in TypeScript instead would put every wide glyph in the
layout off by one, and only on the lines that have one.

**`fillRect` and `setCellCode` exist because a frame makes thousands of calls.**
A background through `setCell` was one crossing of the boundary per cell and one
decode of the same string each time, 1920 of each for an 80x24 pane; a braille
chart allocated a string per plotted cell and handed it straight back to be
decoded.

**A TUI example cannot live under `examples/`.** Every gate that walks that
directory hands the program a pipe, and a program that cannot see a terminal
does not draw. `benchmarks/tui/golden.sh` is where the scenes live, and it runs
`--rc-check` and `--sanitize` over the same frames so the two gates they would
have been in are not lost.

**The golden files are only worth having if they are node's answer.** A scene
that imports nothing of this compiler's own says `// node-comparable:` at the
top, and the gate runs node against it on the same pty and requires the same
bytes. `benchmarks/tui/scenes/tty.ts` is the one that does.

**`TERM` in the gate is a name no terminfo database has.** It lands on
termbox2's built-in xterm table, so a recording does not depend on which
terminfo the machine ships, and the fallback path gets exercised at the same
time.

## Who owns a keystroke

This is the question a TUI library gets wrong most often, so it is settled here
rather than left to whoever adds the next control.

**Nothing in `lib/tui/` reads an event.** There is no dispatcher, no widget tree
to bubble through, and no key that means something before the program says so.
What a control has instead is `onKey(e)` and `onMouse(e, area)`: methods a
program calls, that answer whether they used the event, and whose every branch
is a public method beside them. `Input.onKey` binds ctrl-w to delete a word; a
program that wants ctrl-w for something else does not call `onKey` and calls
`deleteWordLeft()` from its own keys. `Focus.handle(e)` moves focus on tab; a
program that wants ctrl-n does not call it and calls `focus.next()`.

That is ratatui's side of the trade -- you own the loop -- with the tedious part
written down rather than left out. The defaults exist so that a form is not two
hundred lines of key comparison before it does anything; they are defaults and
not rules because a terminal program's key map is the one thing its author
always has an opinion about.

**Navigation matches `e.name` and reads the modifiers beside it; a chord matches
`e.binding`.** They are not the same question and conflating them is a bug that
looks like a missing feature: a shift-arrow's binding is `"shift-left"`, so a
handler testing `binding === "left"` silently loses every selection made with
the keyboard. `binding` is for `ctrl-c`; `name` plus `e.shift` is for an arrow.

## What the ceiling is

Uncapped at 200x50 on a pty: 37,800 frames a second when one row changes, 4,600
when every cell does, 1,600 for a braille field of eighty thousand dots. The
frame rates a program picks are constants in that program and not limits here;
`examples/tui/monitor.ts` draws at thirty because it is a system monitor and the
bytes are what a remote session pays, not because thirty is what this can do.

`benchmarks/tui/effects.ts` is TerminalTextEffects' `slide` at the parameters
`ttfx` published against, and it runs 2.2x faster per frame than that Rust port
while writing to a pty rather than to `/dev/null`. The asymmetry runs the other
way too, and is worth stating: their engine is general and this is one effect's
path. What the number settles is only that the rendering layer is not what such
a port would be waiting on, and that no lower-level API is needed for it. The
two that were needed are already here: `fillRect` and `setCellCode`.

The one library bug that mattered was in `Canvas.plot`, which built its braille
bit table as an array literal inside the method, so a chart plotting eighty
thousand dots a frame allocated four hundred thousand arrays. Hoisting it took
that benchmark from 361 frames a second to 1,600. Look there first.

## What is left

**Reading keys through the event loop.** `pollEvent` blocks, which is what
ratatui's own model is and what a render-present-wait loop wants. A program that
also has timers or sockets has to choose. `tb_get_fds` hands out the tty
descriptor and the resize pipe, so the poller in `runtime/poll.c` could watch
both and an `onKey` registration would be an ordinary event member. The trap
there is written in `CLAUDE.md`: a helper that keeps a closure must take a
reference on it, and `ts_set_timeout` is the one to copy.

**Mouse events are delivered and nothing above them uses one.** `setInputMode`
takes the flag and an event carries the button and the position, so a `List`
that selects on a click is TypeScript and not a new helper.

**Colour quantisation for a terminal that is not truecolor.** `setOutputMode`
takes `"256"`, `"216"` and `"grayscale"`, and the styles in `lib/tui/style.ts`
are 24-bit. A terminal in one of the narrower modes gets the low bits of an RGB
value rather than the nearest colour it has, which is wrong and is a table.

**Widgets that were not built.** ratatui has `Canvas` shapes (lines, rectangles,
maps), `Calendar` and `LineGauge`. Each is TypeScript in `lib/tui/` and none
needs anything from the C.

**The controls that are built** are `Input`, `TextArea`, `Checkbox`,
`RadioGroup`, `Select` and `Menu`, in `lib/tui/input.ts` and `lib/tui/menu.ts`.
Text is held as grapheme clusters from `tsllvm:tui`'s own walk, which is the
same one that draws: a backspace by codepoint takes one person off a family
emoji and leaves a bare accent behind an `é`, and a selection by character cuts
a skin tone off a thumb.

**What a terminal will not tell you, and so neither will this.** There is no
system clipboard: `cut` and `copy` answer the text and what happens to it is the
program's. There is no bracketed paste (`?2004h`), so a paste arrives as the
keystrokes it is made of; termbox's parser would have to learn `\x1b[200~`
first. There are no terminal focus events (`?1004h`) for the same reason. And
there is no kitty keyboard protocol, so a key *release* is not reported at all
and ctrl-arrow arrives without its modifier, which is why word motion is bound
to alt-arrow as well.

**`tsllvm:` has one entry.** The namespace is the mechanism and `tui` is its
first user. `src/api/mod.rs`'s `LIBRARIES` is where a second TypeScript one goes
and `MODULES` where a second table one does.
