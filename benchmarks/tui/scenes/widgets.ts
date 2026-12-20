// not-in-conformance: `ferrits:tui` is this compiler's own surface and node has
// no such module. `golden.sh` is the gate for this file.
//
// Every widget at once, so that a change to one of them shows up as a changed
// golden file rather than as nothing at all. Nothing here reads the clock, the
// environment or the terminal's own size.
import {
  Align, Axis, Bar, BarChart, Block, BorderSet, Borders, Chart, Color, Constraint,
  Dataset, Gauge, Layout, Line, List, ListState, Paragraph, Rect, Row, Scrollbar,
  Span, Sparkline, Style, Table, Tabs, Terminal, centred, rgb,
} from "ferrits:tui/widgets";

const t = new Terminal().open("off");
const list = new ListState();
list.select(1);
const table = new ListState();
table.select(0);

const wave: number[][] = [];
for (let i = 0; i <= 40; i++) wave.push([i, Math.sin(i / 5)]);

t.draw((s) => {
  const rows = Layout.vertical([
    Constraint.length(1),
    Constraint.length(8),
    Constraint.fill(1),
    Constraint.length(3),
  ]).split(s.area);

  new Tabs(["files", "search", "help"], 1)
    .withHighlight(Style.fore(Color.black).on(Color.cyan).bold())
    .render(s.sub(rows[0]!));

  const top = Layout.horizontal([Constraint.percentage(45), Constraint.min(20)])
    .spacing(1)
    .split(rows[1]!);

  new Paragraph([
    Line.raw("the quick brown fox jumps over the lazy dog"),
    new Line([Span.raw("mixed "), new Span("styled", Style.fore(Color.magenta).italic())]),
    Line.raw("中文 and ⚠️ and 👨‍👩‍👧 in one line"),
  ])
    .withWrap(true)
    .withBlock(Block.bordered().withSet(BorderSet.rounded()).withTitle("paragraph"))
    .render(s.sub(top[0]!));

  List.of(["alpha", "beta", "gamma", "delta", "epsilon"], list)
    .withSymbol("> ")
    .withHighlight(Style.fore(Color.yellow).bold())
    .withBlock(Block.bordered().withTitle("list").withTitleAlign(Align.centre))
    .render(s.sub(top[1]!));

  const mid = Layout.horizontal([Constraint.percentage(55), Constraint.fill(1)]).split(rows[2]!);

  new Chart(
    [Dataset.line("sin", wave, Style.fore(rgb(0x56, 0xb6, 0xc2)))],
    Axis.of(0, 40, ["0", "20", "40"]),
    Axis.of(-1, 1, ["-1", "0", "1"]),
  )
    .withBlock(Block.bordered().withSet(BorderSet.thick()).withTitle("chart"))
    .render(s.sub(mid[0]!));

  new Table(
    [Row.of(["core.c", "4.2k"]), Row.of(["text.c", "9.1k"]), Row.of(["tui.c", "1.3k"])],
    [Constraint.fill(2), Constraint.length(6)],
    table,
  )
    .withHeader(Row.styled(["unit", "size"], Style.none().bold().underline()))
    .withBlock(Block.bordered().withTitle("table").withBorders(Borders.all))
    .render(s.sub(mid[1]!));

  const bottom = Layout.horizontal([
    Constraint.percentage(40),
    Constraint.percentage(40),
    Constraint.fill(1),
  ])
    .spacing(1)
    .split(rows[3]!);

  new Gauge(0.62)
    .withLabel("62% built")
    .withBlock(Block.bordered().withTitle("gauge"))
    .render(s.sub(bottom[0]!));

  new BarChart([new Bar("a", 3), new Bar("b", 7), new Bar("c", 5)])
    .withBarWidth(4)
    .withStyle(Style.fore(Color.green))
    .render(s.sub(bottom[1]!));

  new Sparkline([1, 4, 2, 8, 5, 7, 3])
    .withStyle(Style.fore(Color.magenta))
    .render(s.sub(centred(bottom[2]!, 7, 1)));

  new Scrollbar(100, 20, 40)
    .withThumbStyle(Style.fore(Color.blue))
    .render(s.sub(new Rect(s.area.w - 1, rows[2]!.y, 1, rows[2]!.h)));
});

t.close();
