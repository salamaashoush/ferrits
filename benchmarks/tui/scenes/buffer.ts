// not-in-conformance: `ferrits:tui` is this compiler's own surface.
//
// The document under an editor: the tree of lines, the cursor that moves over
// it in grapheme clusters, and the undo stack whose unit is a group.
//
// What this pins that no screen would show. A tree of lines has a shape, and a
// shape that stops being balanced is a rope with all of a tree's cost and none
// of its benefit, so the depth is written down. An undo entry holds text and
// not positions, so undo and redo are the same operation with two fields
// swapped; the test for that is a document that comes back exactly. And a
// cursor that counted codepoints rather than clusters would take one person off
// the family emoji below and leave a bare accent behind the `é`.
import {
  Block, BorderSet, Color, Constraint, Layout, Rope, Style, Surface, Terminal,
  TextArea, TextBuffer,
} from "ferrits:tui/widgets";

const t = new Terminal().open("off");
const out = process.stdout;

// The tree, on its own.
const r = new Rope("alpha\nbeta\ngamma");
out.write(`lines=${r.lines} first=${r.line(0)} last=${r.line(r.lines - 1)}\n`);
r.replace(1, 2, ["BETA", "extra"]);
out.write(`after replace: ${JSON.stringify(r.text)}\n`);
r.setLine(0, "ALPHA");
out.write(`after setLine: ${JSON.stringify(r.slice(0, 2).join("|"))}\n`);

// Big enough that the shape matters, and every line still where it was put.
const many: string[] = [];
for (let i = 0; i < 20000; i++) many.push(`line ${i}`);
const big = Rope.of(many);
let intact = true;
for (let i = 0; i < 20000; i += 97) {
  if (big.line(i) !== `line ${i}`) intact = false;
}
out.write(`20000 lines: depth=${big.depth} intact=${intact}\n`);
// Scattered inserts, which is what makes a tree lean if the joins do not
// rebalance. The depth after has to still be a logarithm.
for (let i = 0; i < 4000; i++) big.replace((i * 7) % big.lines, (i * 7) % big.lines, ["x"]);
out.write(`after 4000 inserts: lines=${big.lines} depth=${big.depth}\n`);

// The cursor, over the clusters a person sees.
const b = new TextBuffer("héllo 👨‍👩‍👧 中文\nsecond line\nthird");
out.write(`rows=${b.rows} columns0=${b.columns(0)} widthOfRow=${b.columnOf(0, b.columns(0))}\n`);
b.moveTo(0, 7, false);
b.backspace();
out.write(`backspace over a family: ${JSON.stringify(b.line(0))}\n`);
b.undoStep();
out.write(`undone: ${JSON.stringify(b.line(0))}\n`);
b.redoStep();
out.write(`redone: ${JSON.stringify(b.line(0))}\n`);
b.undoStep();

// A selection across lines, cut and put back.
b.select(0, 2, 2, 3);
out.write(`selection=${JSON.stringify(b.selection)}\n`);
const cut = b.cut();
out.write(`after cut: ${JSON.stringify(b.value)} took ${JSON.stringify(cut)}\n`);
b.undoStep();
out.write(`restored: ${b.value === "héllo 👨‍👩‍👧 中文\nsecond line\nthird"}\n`);

// Whole lines, which is what an editor's `dd` and a form's ctrl-d both are.
b.moveTo(1, 3, false);
const taken = b.deleteLines(1, 1);
out.write(`deleteLines took ${JSON.stringify(taken)} left ${b.rows} rows, cursor ${b.row},${b.column}\n`);
b.undoStep();
out.write(`and back: rows=${b.rows}\n`);

// A group is a step: everything between `begin` and `commit` goes back at once,
// however many edits it was and however many of them opened a step of their
// own. `insert` is one that does, so a flag here rather than a depth let the
// inner `commit` close the outer group and four typed characters undid one at
// a time. `depth=1` below is the whole of what that fix is.
const g = new TextBuffer("one");
g.undo.begin();
g.moveTo(0, 3, false);
g.insert(" two");
g.insert(" three");
g.undo.commit();
out.write(`grouped: ${JSON.stringify(g.value)} depth=${g.undo.depth}\n`);
g.undoStep();
out.write(`one step back: ${JSON.stringify(g.value)} canRedo=${g.undo.canRedo}\n`);
g.redoStep();
out.write(`and forward: ${JSON.stringify(g.value)}\n`);

// And the frame: a `TextArea` is a view of one of these, scrolled into a
// document far larger than the pane, which is the path the old shape could not
// take at all.
const doc: string[] = [];
for (let i = 0; i < 5000; i++) doc.push(`${`${i}`.padStart(4, " ")}  const value = compute(${i});`);
const area = new TextArea(doc.join("\n"));
area.moveTo(2500, 20, false);
area.buffer.select(2500, 14, 2502, 8);

t.draw((s: Surface) => {
  const rows = Layout.vertical([Constraint.fill(1), Constraint.length(1)]).split(s.area);
  const block = Block.bordered()
    .withSet(BorderSet.rounded())
    .withTitle(" 5000 lines ")
    .withBorderStyle(Style.fore(Color.darkGrey));
  block.render(s.sub(rows[0]!));
  area.render(s.sub(block.inner(rows[0]!)));
  s.sub(rows[1]!).text(
    0,
    0,
    ` ${area.row + 1},${area.column + 1}   ${area.rows} lines   scroll ${area.scrollY}`,
    Style.fore(Color.grey),
  );
});
t.close();
