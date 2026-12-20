// not-in-conformance: `ferrits:tui` is this compiler's own surface and node has
// no such module.
//
// What a frame costs, in the only way the number means anything: run at two
// frame counts and take the difference, so the setup, the teardown and the
// first flush -- which is always a full repaint -- cancel out. `slope.py` is
// the half that does the arithmetic; this half only draws and reports what its
// own clock saw.
//
// Four scenes, because the two axes that matter are independent: whether the
// frame changed everywhere or in one row, and whether the text is ASCII or
// carries the wide and multi-codepoint clusters a real interface has in it.
import { performance } from "node:perf_hooks";
import {
  Block, Constraint, Color, Layout, Line, List, ListState, Paragraph, Row,
  Span, Style, Table, Terminal,
} from "ferrits:tui/widgets";

const argv = process.argv;
const frames = Number(argv[2] ?? "200");
const full = (argv[3] ?? "0") === "1";
const wide = (argv[4] ?? "0") === "1";

const plain = ["alpha", "beta", "gamma", "delta", "epsilon", "zeta", "eta", "theta"];
const fancy = ["中文 alpha", "⚠️ beta", "👨‍👩‍👧 gamma", "👍🏽 delta", "café epsilon", "🇩🇪 zeta", "eta", "theta"];
const rows = wide ? fancy : plain;
const body = wide
  ? "中文 the quick brown fox ⚠️ jumps over 👨‍👩‍👧 the lazy dog"
  : "the quick brown fox jumps over the lazy dog";

const t = new Terminal().open("off");
const state = new ListState();

const start = performance.now();
for (let f = 0; f < frames; f++) {
  // A full frame changes every cell, so the diff has nothing to skip; a partial
  // one moves the selection and leaves the rest where it was.
  state.select(full ? 0 : f % rows.length);
  const tint = full ? Style.fore(0x101010 * (f % 200) + 0x203040) : Style.none();
  t.draw((s) => {
    const panes = Layout.horizontal([
      Constraint.percentage(40),
      Constraint.percentage(30),
      Constraint.fill(1),
    ]).split(s.area);

    Paragraph.of(body)
      .withWrap(true)
      .withStyle(tint)
      .withBlock(Block.bordered().withTitle("text").withStyle(tint))
      .render(s.sub(panes[0]!));

    List.of(rows, state)
      .withSymbol("> ")
      .withStyle(tint)
      .withHighlight(Style.fore(Color.yellow).bold())
      .withBlock(Block.bordered().withTitle("list"))
      .render(s.sub(panes[1]!));

    new Table(
      [Row.of(["core", "4.2k"]), Row.of(["text", "9.1k"]), Row.of(["tui", "1.3k"])],
      [Constraint.fill(2), Constraint.length(6)],
      new ListState(),
    )
      .withHeader(Row.styled(["unit", "size"], Style.none().bold()))
      .withStyle(tint)
      .withBlock(Block.bordered().withTitle("table"))
      .render(s.sub(panes[2]!));
  });
}
const ns = Math.round((performance.now() - start) * 1e6);

t.close();
console.error(`ns=${ns} frames=${frames}`);
