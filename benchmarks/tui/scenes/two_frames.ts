// not-in-conformance: `ferrits:tui` is this compiler's own surface and node has
// no such module, so there is nothing to compare against. `golden.sh` is the
// gate for this file instead.
//
// The same frame, and then one row of it changed. Everything here is fixed:
// no clock, no environment, no terminal size read back, so the bytes are the
// same on every machine and the golden file means something.
import { Block, Constraint, Layout, List, ListState, Paragraph, Style, Color, Terminal }
  from "ferrits:tui/widgets";

const t = new Terminal().open("off");
const rows = ["alpha", "beta", "gamma", "delta"];
const state = new ListState();
state.select(1);

t.draw((s) => {
  const panes = Layout.horizontal([Constraint.percentage(50), Constraint.fill(1)]).split(s.area);
  Paragraph.of("the quick brown fox\njumps over the lazy dog")
    .withBlock(Block.bordered().withTitle("text"))
    .render(s.sub(panes[0]!));
  List.of(rows, state)
    .withSymbol("> ")
    .withHighlight(Style.fore(Color.yellow).bold())
    .withBlock(Block.bordered().withTitle("list"))
    .render(s.sub(panes[1]!));
});

// The second frame differs from the first in one row and nothing else, which
// is what a selection moving down a list is. What that costs is the number the
// whole renderer is judged on: one SGR, one cursor move and the text.
state.select(2);
t.draw((s) => {
  const panes = Layout.horizontal([Constraint.percentage(50), Constraint.fill(1)]).split(s.area);
  Paragraph.of("the quick brown fox\njumps over the lazy dog")
    .withBlock(Block.bordered().withTitle("text"))
    .render(s.sub(panes[0]!));
  List.of(rows, state)
    .withSymbol("> ")
    .withHighlight(Style.fore(Color.yellow).bold())
    .withBlock(Block.bordered().withTitle("list"))
    .render(s.sub(panes[1]!));
});

t.close();
