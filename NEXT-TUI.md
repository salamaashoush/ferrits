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
one line of `crates/tsllvm/src/api/tui.rs`. It is the part that has to be C.

**`lib/@tsllvm/tui/`** is TypeScript, compiled with the program that imports it. Every
widget, the layout solver, the text wrapping, the styles and the event shape,
and above them the document, the window tree, the tokeniser and the modes.

**`runtime/pty.c`** is the second thing that has to be C, and it arrived with
the terminal pane: seven `ts_pty_*` helpers over `posix_openpt` and a fork,
under `tsllvm:pty`. node has no surface for this at all -- `child_process`
cannot give a child a controlling terminal, and without one a shell runs no job
control, draws no prompt and answers `isatty` with a no.

## Decided, and not open

**The widgets are TypeScript.** A widget tree is monomorphic classes with
vtables over reference counting, with no collector to pause a frame, and every
call from a program into a widget is one the optimiser can see through. The
alternative was a line of `crates/tsllvm/src/api/tui.rs` per widget method and a call boundary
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
does not draw. `just tui` is where the scenes live, and it runs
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

**Nothing in `lib/@tsllvm/tui/` reads an event.** There is no dispatcher, no widget tree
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
takes `"256"`, `"216"` and `"grayscale"`, and the styles in `lib/@tsllvm/tui/style.ts`
are 24-bit. A terminal in one of the narrower modes gets the low bits of an RGB
value rather than the nearest colour it has, which is wrong and is a table.

**Widgets that were not built.** ratatui has `Canvas` shapes (lines, rectangles,
maps), `Calendar` and `LineGauge`. Each is TypeScript in `lib/@tsllvm/tui/` and none
needs anything from the C.

**The controls that are built** are `Input`, `TextArea`, `Checkbox`,
`RadioGroup`, `Select` and `Menu`, in `lib/@tsllvm/tui/input.ts` and `lib/@tsllvm/tui/menu.ts`.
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

**`tsllvm:` has four entries now.** `tsllvm:tui` and `tsllvm:pty` are tables in
`MODULES`; `tsllvm:tui/widgets` and `tsllvm:tui/editor` are TypeScript in
`LIBRARIES`. The editor is a surface of its own rather than more of `widgets`
because a program that wants a form should not compile a mode machine into
itself to get one.

## The editor, and what it needed underneath

Built against this layer, as the proof it can carry one: `examples/tui/vim.ts`.
Splits, a file tree, syntax highlighting, modal editing, a menu bar, a command
line, and a shell in a pane. What it needed that was not here:

**A document that is not `TextArea`.** `lib/@tsllvm/tui/rope.ts`. A balanced tree whose
leaves hold a run of lines, so an edit is a walk of the depth and a copy of one
leaf. `TextArea` held `string[][]` and rebuilt it, which is right for a form
field and is 212 us a keystroke on fifty thousand lines wherever in the file the
keystroke was. `benchmarks/tui/rope.ts` runs both shapes over the same document:

```
load 50,000 lines       64.0 ms    ->   0.6 ms
an edit at the top     143.4 us    ->   0.92 us
an edit at the bottom  159.0 us    ->   2.75 us
two cursors at opposite ends       ->   1.94 us
one line read                      ->   0.05 us
a forty-line viewport              ->   0.26 us
```

**Lines are strings and not cluster arrays.** Splitting fifty thousand lines
into their graphemes at load is two million strings and most of that 64 ms. The
walk is 0.85 us a line and is only needed where a *cursor* is, which is three
lines a frame, so it happens there behind a four-entry cache. `TextArea` keeps a
second cache of the rows it draws, because it draws a cell at a time.

**A gap buffer would have answered the same benchmark** and was not taken.
Splits put two cursors on one buffer, and two cursors far apart is exactly what
turns a gap buffer back into a copy of the file per keystroke.

**Windows are a tree over the layout solver**, `lib/@tsllvm/tui/split.ts`. `ctrl-w
hjkl` is geometry and not the tree: two panes can be siblings and not touch,
and two that touch can be cousins. Found by walking the tree it also answered
nothing when the cursor sat on the row a separator occupies.

**A view is not a document.** The buffer holds the cursor an edit happens at
and a `View` holds a remembered one, so two windows on one file each stay where
they were looking. That is vim's own model and it is why `focus`/`sync` exist.

**The tokeniser is a table per language**, `lib/@tsllvm/tui/syntax.ts`, with a state
number carried from one line to the next for what a block comment and a
template literal leave open. Rust's comments nest and C's do not, which is why
the state is a depth. Five languages, one pass, no backtracking.

**Not tree-sitter**, which is a C library and a build system on a link line
this project cleared. **Not `RegExp` either, and that one was a gap**: a sticky
pattern is what a tokeniser wants, and `y` was refused at construction. It is
built now, so a regex-driven tokeniser is possible; the hand-written scanner
stayed because it is one pass and needs no matcher call per pattern per
position.

**A terminal inside a terminal** is `lib/@tsllvm/tui/vt.ts` over `tsllvm:pty`. The
parser opens nothing, which is what makes it testable: a scene feeding it a
fixed string records the same frame every time, where one that spawned a shell
would record that machine's hostname. Real neovim runs in a pane, takes the
alternate screen and reports its buffer modified.

**A tree widget and its icons** are `lib/@tsllvm/tui/tree.ts`. Nerd Font glyphs are one
Private Use Area codepoint and `widthOf` measures them as one cell, so a tree
drawn with them lines up; the ASCII set is the default, because a terminal
without the font draws a replacement box for every icon.

## What that cost the compiler, which is the part worth keeping

Four bugs, none of them in the TUI, all found by writing a program against it.

**A closure keeps what it names.** Escape analysis walked the statements a
`const` was declared among and nothing else, so `const p = new C(); return () =>
p.n` put `p` in the frame and handed the closure a pointer into it: a confirmed
heap-use-after-free. A top-level `const` read from any function is worse, being
a module global holding a frame address whose fields nothing releases.

**A body that owns nothing counted can still overwrite something.** The
counting pass returns early where no local of its own is counted. `n.kids = []`
is one statement with no local, and the array the field held was dropped on the
floor.

**`exec` answers `null` as well.** The table declared a `MatchResult`, so
`console.log` of a failed one walked the sentinel as an array and segfaulted.

**An undo stack needs a depth and not a flag.** The buffer's own `insert` opens
a step, so an editor operator that opened one had it closed underneath: four
typed characters undid one at a time.

## What a keystroke costs

Measured at line 25,000 of a 50,000-line file, insert plus a full frame:

```
before   13.7 ms      the highlighter rescanned from line one on every edit
after    50 us
```

The frontier of known line states is right above an edit and unknown below it,
and the buffer is the only thing that knows which row that was.

## The gaps a program written against this actually hit

Each one is a refusal or a crash reached by writing the editor, and each is a
line to delete when it is closed. `tests/types/` is where a *type* gap goes,
countable by `just types`; these are the rest.

- **`a.length = 0`** on an array: "assigning to a field of `number[]` is not
  supported yet in the MIR builder". Truncating in place has no spelling, so
  everything here rebuilds or splices.
- **`readFileSync(0, "utf8")`** on a descriptor: the signature takes a path.
- **`(void)expr`** as a statement is a parse error. Harmless, and the
  workaround is to not write the parameter.
- **`x as "a" | "b"`** cannot narrow a `string`: "cannot reinterpret `string`
  as ...". The function has to answer the union type in the first place, which
  is what `Editor.cursorShape` does.
- **`new RegExp(p)` from a variable** builds and matches, and is interpreted
  rather than compiled. A pattern written down gets the emitted matcher.
- **A `y` pattern written down** has no `lastIndex` to carry, so the sticky
  loop is written against `new RegExp(src, "y")` rather than `/src/y`.

## What is still left

**Colour quantisation for a terminal that is not truecolor.** `setOutputMode`
takes `"256"`, `"216"` and `"grayscale"`, and the styles are 24-bit. A terminal
in one of the narrower modes gets the low bits of an RGB value rather than the
nearest colour it has, which is wrong and is a table.

**Bracketed paste, focus events and the kitty keyboard protocol.** Still none
of them: termbox's parser would have to learn `\x1b[200~` first, and a key
*release* is not reported at all. `DECSCUSR` went the other way and needed no
parser change, being something written rather than read.

**A system clipboard.** `cut` and `copy` answer the text. OSC 52 would write to
the real one and cannot read it back, which is why `"+` is an ordinary register
with a name people recognise.

**The VT parser is a subset.** Enough for a shell, `less`, `htop` and neovim:
the alternate screen, scroll regions, insert and delete of lines and
characters, SGR including 256 and truecolor, OSC titles, cursor reports.
Not sixel, not mouse reports forwarded to the child, not double-width lines.

**Reading keys through the event loop.** `pollEvent` blocks, which is what a
render-present-wait loop wants. A program with a terminal pane already has to
choose, and picks a deadline: `waitFor(16)` while a child is running. `tb_get_fds`
hands out the tty descriptor and the resize pipe, so the poller in
`runtime/poll.c` could watch both and an `onKey` registration would be an
ordinary event member.
