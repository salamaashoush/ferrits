# The terminal

`tsllvm:tui` is a terminal user interface library with ratatui's widgets, in
three layers whose boundary is the whole design: a vendored C cell buffer that
owns the bytes, seventeen C helpers over it, and everything else in TypeScript
compiled with the program that draws. Node has no such surface, so the module
carries this project's prefix, and the gate that stands in for a comparison
against node is the escape bytes themselves, recorded on a pseudoterminal.
`tsllvm:pty`, a pseudoterminal and a child on the far end, arrived with the
terminal pane and is the second thing here that has to be C.

## The three layers

`runtime/vendor/termbox2/` is 4,321 lines of MIT-licensed C in one header. It
owns the cell buffer, the diff against what is on the screen, the escape
encoder and the terminal's modes. It was measured against termpaint,
notcurses and tuibox before it was chosen and beat termpaint 11x to 34x on time
and by six on the bytes a frame emits, which is the number that decides it
because it is what a session over a network pays; `runtime/vendor/NOTICE` has
the measurements. `runtime/tui.c` is the `ts_tui_*` helpers and nothing above
them, each one line of `crates/tsllvm/src/api/tui.rs`, and `runtime/pty.c` is
seven `ts_pty_*` helpers over `posix_openpt` and a fork. Everything else is
`lib/@tsllvm/tui/`: every widget, the layout solver, the text wrapping, the
styles and the event shape, and above them the document, the window tree, the
tokeniser and the modes. A program imports `tsllvm:tui/widgets` or
`tsllvm:tui/editor`, the two entry points the package's `exports` names.

**The widgets are TypeScript** because a widget tree is monomorphic classes
with vtables over reference counting, with no collector to pause a frame, and
every call from a program into a widget is one the optimiser can see through.
The alternative was a line of the API table per widget method and a call
boundary in the middle of the render pass. What that costs, at 120x40, as the
marginal cost of one frame measured by the difference between a 200-frame run
and a 2,200-frame one (`benchmarks/tui/bench.sh`):

```
partial, ascii              17.3 us/frame     112.6 bytes/frame
full,    ascii              26.7               2057.4
partial, wide+emoji         18.4                131.9
full,    wide+emoji         27.3               2048.4
```

The bare C loop underneath is 9.7 us and 107 bytes for a partial update, so a
layout solve, three widgets and a paragraph wrap cost eight microseconds and
six bytes a frame between them.

**Nothing above termbox2 holds a cell buffer.** termbox already has one and
diffs it, so a second would be the same bytes copied twice a frame. What
`Surface` adds is the clipping, which is the invariant a buffer was providing
rather than the storage. `fillRect` and `setCellCode` exist because a frame
makes thousands of calls: a background through `setCell` was one crossing of
the boundary per cell and one decode of the same string each time, 1,920 of
each for an 80x24 pane.

**The layout solver is one pass and not cassowary.** A general solver answers
a system where any slot may be expressed in terms of any other and pays a
simplex pass per frame for it. What a terminal layout asks is a total divided
once: the fixed slots take what they want, the weighted ones share the
remainder, and the flexible ones shrink in a fixed order when the sum is too
large. One array, no simplex, exact in cells.

**A width has one table.** `widthOf`, the column budget on `print` and the
renderer's own advance all come from `tb_cluster_next`. A wrapper that measured
in TypeScript would put every wide glyph in the layout off by one, on the lines
that have one. The vendored copy carries two patches, both marked in the
source. `tb_init` answered `TB_ERR_UNSUPPORTED_TERM` for any `TERM` its six
built-in tables and the system terminfo could not resolve, so `foot-extra` and
an unset `TERM` each stopped a program before it drew. And `tb_print_ex` walked
codepoints rather than grapheme clusters, drawing `U+26A0 U+FE0F` at width 1, a
ZWJ family at 6 and a skin tone at 4, against the 2 that kitty, foot, wezterm
and ghostty render. `TB_OPT_ATTR_W` and `TB_OPT_EGC` are forced in the vendored
header itself, through upstream's own `TB_LIB_OPTS` block. They used to be the
caller's, and a translation unit that set them differently from the one holding
the implementation agreed with it about no structure at all, `uintattr_t` and
two fields of every `struct tb_cell` changing width with the first.

**An event is node's `keypress`, not termbox's numbers.** `TB_KEY_ARROW_UP` is
0xffe9 and `TB_KEY_CTRL_C` is 3, and a surface that made a program write those
would be a C header transcribed into TypeScript. What crosses the boundary is
`"up"` and `"c"` with a modifier bit beside it, and the fifty constants stay in
`runtime/tui.c`.

## Who owns a keystroke

Nothing in `lib/@tsllvm/tui/` reads an event. There is no dispatcher, no widget
tree to bubble through, and no key that means something before the program
says so. A control has `onKey(e)` and `onMouse(e, area)`: methods a program
calls, that answer whether they used the event, and whose every branch is a
public method beside them. `Input.onKey` binds ctrl-w to delete a word; a
program that wants ctrl-w for something else does not call `onKey` and calls
`deleteWordLeft()` from its own keys. `Focus.handle(e)` moves focus on tab and
is one optional line, because `focus.next()` and `focus.set(id)` are public.
That is ratatui's side of the trade, the program owning the loop, with the
tedious part written down rather than left out. The defaults exist so a form is
not two hundred lines of key comparison before it does anything, and they are
defaults rather than rules because a terminal program's key map is the one
thing its author always has an opinion about.

Navigation matches `e.name` and reads the modifiers beside it; a chord matches
`e.binding`. A shift-arrow's binding is `"shift-left"`, so a handler testing
`binding === "left"` silently loses every selection made with the keyboard.

The controls are `Input`, `TextArea`, `Checkbox`, `RadioGroup`, `Select` and
`Menu`, and text in them is held as grapheme clusters from the same walk that
draws: a backspace by codepoint takes one person off a family emoji and leaves
a bare accent behind an `é`. Interaction is keyboard, mouse (press, drag,
release, wheel, hover), resize and focus.

## The editor, and what it needed underneath

`examples/tui/vim.ts` is the proof the layer can carry a program: splits, a
file tree, syntax highlighting, modal editing, a menu bar, a command line and a
shell in a pane, under `tsllvm:tui/editor`, which is a surface of its own
because a program that wants a form should not compile a mode machine into
itself to get one.

The document is a rope, `lib/@tsllvm/tui/rope.ts`: a balanced tree whose
leaves hold a run of lines, so an edit is a walk of the depth and a copy of one
leaf. `TextArea` held `string[][]` and rebuilt it, which is right for a form
field and is 212 us a keystroke on fifty thousand lines. `benchmarks/tui/rope.ts`
runs both shapes over the same document:

```
load 50,000 lines       64.0 ms    ->   0.6 ms
an edit at the top     143.4 us    ->   0.92 us
an edit at the bottom  159.0 us    ->   2.75 us
two cursors at opposite ends       ->   1.94 us
one line read                      ->   0.05 us
a forty-line viewport              ->   0.26 us
```

Lines are strings rather than cluster arrays, because splitting fifty
thousand lines into graphemes at load is two million strings and most of that
64 ms; the walk is 0.85 us a line and is needed only where a cursor is, which is
three lines a frame, behind a four-entry cache. A gap buffer would have
answered the same benchmark and was not taken, because splits put two cursors
on one buffer and two cursors far apart is what turns a gap buffer back into a
copy of the file per keystroke. Windows are a tree over the layout solver
(`split.ts`), and `ctrl-w hjkl` is geometry rather than the tree, since two
panes can be siblings and not touch. A view is not a document: the buffer holds
the cursor an edit happens at and a `View` a remembered one, so two windows on
one file each stay where they were looking, which is vim's own model.

The tokeniser (`syntax.ts`) is a table per language with a state number
carried from one line to the next for what a block comment leaves open, five
languages in one pass with no backtracking. Not tree-sitter, a C library and a
build system on a link line this project cleared, and not `RegExp`, which a
sticky pattern would serve but at a matcher call per pattern per position. A
keystroke at line 25,000 of a 50,000-line file, insert plus a full frame, went
from 13.7 ms to 50 us once the highlighter stopped rescanning from line one:
the frontier of known line states is right above an edit and unknown below it,
and the buffer is the only thing that knows which row that was.

`vt.ts` is a terminal inside a terminal over `tsllvm:pty`. The parser opens
nothing, which is what makes it testable: a scene feeding it a fixed string
records the same frame every time. It is a subset, enough for a shell, `less`,
`htop` and neovim: the alternate screen, scroll regions, insert and delete of
lines and characters, SGR through truecolor, OSC titles and cursor reports.
`tree.ts` is a tree widget whose Nerd Font glyphs measure as one cell, with
ASCII as the default because a terminal without the font draws a box per icon.

Writing the editor found four compiler bugs, none in the TUI. A closure that
named a `const` declared among the statements the escape analysis walked was
handed a pointer into the frame. A body owning nothing counted still overwrote
a counted field. `exec` answers `null` and the table said it did not. And an
undo stack needs a depth rather than a flag.

## What the ceiling is

Uncapped at 200x50 on a real pty with a reader draining it
(`benchmarks/tui/fps.sh`): 37,800 frames a second when one row changes, 4,600
when every cell does, 1,600 for a braille field of eighty thousand dots. The
frame rates a program picks are constants in that program: `examples/tui/monitor.ts`
draws at thirty because the bytes are what a remote session pays.
`benchmarks/tui/effects.ts` is TerminalTextEffects' `slide` at the parameters
`ttfx` published its own number against: 336 frames in 31.2 ms, or 10,800 a
second, against the Rust port's 375 frames in 76 ms, writing to a pty where
theirs writes to `/dev/null`. Their engine is general and this is one effect's
path, so what the number settles is only that the renderer is not what such a
port would wait on. The one library bug that mattered was `Canvas.plot`
building its braille bit table as an array literal inside the method, four
hundred thousand arrays a frame, and hoisting it took that benchmark from 361
frames a second to 1,600.

## How it is checked

`just tui` is the gate, and a TUI example cannot live under `examples/`
because every gate that walks that directory hands the program a pipe, and a
program that cannot see a terminal does not draw. The scenes under
`benchmarks/tui/scenes/` are recorded on a pty as golden escape streams, in
three builds (`--release`, `--rc-check`, `--sanitize`), so the two gates the
scenes would otherwise have been in are not lost; a one-row change is 119
bytes, one cursor move and three SGR runs. A scene that imports nothing of this
compiler's own carries `// node-comparable:` and the gate runs node against it
on the same pty and requires the same bytes (`scenes/tty.ts`). `TERM` in the
gate is a name no terminfo database has, so a recording lands on termbox2's
built-in xterm table and does not depend on which terminfo the machine ships.
Grapheme widths are held against `benchmarks/tui/width.c`, and the `.keys`
files beside the interactive scenes are the keystrokes fed to them.

## What is left

Reading keys through the event loop: `pollEvent` blocks, which a
render-present-wait loop wants, and a program with timers or a terminal pane
picks a deadline (`waitFor(16)` while a child runs); `tb_get_fds` hands out the
tty descriptor and the resize pipe, so the poller could watch both and an
`onKey` registration would be an ordinary event member. Colour quantisation for
a terminal that is not truecolor: `setOutputMode` takes `"256"`, `"216"` and
`"grayscale"` and the styles are 24-bit, so a narrower mode gets the low bits
of an RGB value rather than the nearest colour, which is a table. Bracketed
paste, focus events and the kitty keyboard protocol, none of which termbox's
parser reads, so a paste arrives as keystrokes and a key release is not
reported; a system clipboard, OSC 52 being write-only; sixel and forwarded
mouse reports in the VT parser; and ratatui's `Canvas` shapes, `Calendar` and
`LineGauge`, each TypeScript needing nothing from the C. Two refusals a program
against this hits are the compiler's: `a.length = 0` on an array, truncation
having no spelling, and `readFileSync(0, "utf8")` on a descriptor, the
signature taking a path.
