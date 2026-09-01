// Every widget `tsllvm:tui/widgets` has, on three tabs, animated and driven by
// the keyboard and the pointer. What `benchmarks/tui/scenes/widgets.ts` records
// one frame of, left running so it can be looked at.
//
//   tsllvm run examples/tui/showcase.ts
//
// Keys: 1/2/3 or tab to change tab, up/down to move the selection, q to leave.
// The pointer selects a row, sorts a column and picks a tab.
import { performance } from "node:perf_hooks";
import {
  Align, Axis, Bar, BarChart, Block, BorderSet, Borders, Canvas, Chart, Clock,
  Color, Constraint, Dataset, Gauge, Layout, Line, List, ListState, Marker,
  Paragraph, Pulse, Rect, Row, Scrollbar, Span, Sparkline, Spinner, Style,
  Surface, Table, Tabs, Terminal, Tween, centred, mix, rgb,
} from "tsllvm:tui/widgets";

const ITEMS = [
  "alpha", "beta", "gamma", "delta", "epsilon", "zeta", "eta", "theta",
  "iota", "kappa", "lambda", "mu", "nu", "xi", "omicron", "pi",
];
const UNITS = [
  ["core.c", "4.2k", "89%"], ["text.c", "9.1k", "74%"], ["tui.c", "1.3k", "96%"],
  ["net.c", "6.7k", "61%"], ["http.c", "12k", "55%"], ["json.c", "3.9k", "83%"],
  ["regex.c", "2.4k", "91%"], ["fds.c", "1.1k", "78%"],
];
const TABS = ["widgets", "charts", "text"];

const term = new Terminal().open(true);
const clock = new Clock(Date.now());
const list = new ListState();
list.select(2);
const table = new ListState();
table.select(0);
const pulse = new Pulse(2.2);
const spinner = Spinner.dots().withStyle(Style.fore(Color.cyan));
const gauge = new Tween(0, 0.5);
const history: number[] = [];
const wave: number[][] = [];

let tab = 0;
let tick = 0;
let running = true;
let tabsArea = new Rect(0, 0, 0, 0);
let listArea = new Rect(0, 0, 0, 0);
let tableArea = new Rect(0, 0, 0, 0);

while (running) {
  const dt = clock.tick(Date.now());
  tick += dt;
  pulse.tick(dt);
  spinner.advance(dt);
  gauge.to((Math.sin(tick / 2) * 0.5 + 0.5)).tick(dt);
  history.push(Math.sin(tick * 1.7) * 40 + 50);
  if (history.length > 200) history.shift();
  // Written in place rather than emptied and refilled, which is one allocation
  // a frame instead of sixty-two.
  for (let i = 0; i <= 60; i++) {
    const p = wave[i];
    if (p === undefined) wave.push([i, Math.sin(i / 7 + tick)]);
    else p[1] = Math.sin(i / 7 + tick);
  }

  term.draw((s: Surface) => {
    const rows = Layout.vertical([
      Constraint.length(1),
      Constraint.fill(1),
      Constraint.length(1),
    ]).split(s.area);

    tabsArea = rows[0]!;
    new Tabs(TABS, tab)
      .withHighlight(Style.fore(Color.black).on(Color.cyan).bold())
      .withStyle(Style.fore(Color.grey))
      .render(s.sub(rows[0]!));
    s.sub(rows[0]!).aligned(
      0,
      `${spinner.frame} ${Math.round(clock.fps)} fps  ${s.area.w}x${s.area.h}`,
      Style.fore(mix(Color.darkGrey, Color.cyan, pulse.value)),
      Align.right,
      rows[0]!.w,
    );

    const body = rows[1]!;
    if (tab === 0) drawWidgets(s, body);
    else if (tab === 1) drawCharts(s, body);
    else drawText(s, body);

    const keys = [
      new Span(" 1 2 3 ", Style.fore(Color.black).on(Color.grey)),
      new Span(" tab  ", Style.fore(Color.grey)),
      new Span(" up down ", Style.fore(Color.black).on(Color.grey)),
      new Span(" select  ", Style.fore(Color.grey)),
      new Span(" click ", Style.fore(Color.black).on(Color.grey)),
      new Span(" anything  ", Style.fore(Color.grey)),
      new Span(" q ", Style.fore(Color.black).on(Color.grey)),
      new Span(" leave", Style.fore(Color.grey)),
    ];
    let x = 0;
    const bar = s.sub(rows[2]!);
    for (const span of keys) x += bar.text(x, 0, span.text, span.style);
  });

  const e = term.waitFor(16);
  if (e === undefined) continue;
  if (e.isKey) {
    const b = e.binding;
    if (b === "q" || b === "escape" || b === "ctrl-c") running = false;
    else if (b === "tab") tab = (tab + 1) % TABS.length;
    else if (b === "1") tab = 0;
    else if (b === "2") tab = 1;
    else if (b === "3") tab = 2;
    else if (b === "down" || b === "j") list.move(1, ITEMS.length);
    else if (b === "up" || b === "k") list.move(-1, ITEMS.length);
  } else if (e.isMouse) {
    const picked = new Tabs(TABS, tab).indexAt(tabsArea, e.x, e.y);
    if (picked >= 0) tab = picked;
    else if (e.isWheel) list.move(e.wheel * 2, ITEMS.length);
    else if (e.isPress) {
      const row = buildList().rowAt(listArea, e.x, e.y);
      if (row >= 0) list.select(row);
      const trow = buildTable().rowAt(tableArea, e.x, e.y);
      if (trow >= 0) table.select(trow);
    }
  }
}
term.close();

function buildList(): List {
  return List.of(ITEMS, list)
    .withSymbol("> ")
    .withHighlight(Style.fore(Color.black).on(Color.yellow).bold())
    .withBlock(
      Block.bordered().withSet(BorderSet.rounded()).withTitle(" list ")
        .withBorderStyle(Style.fore(Color.darkGrey)),
    );
}

function buildTable(): Table {
  const rows: Row[] = [];
  for (const u of UNITS) rows.push(Row.of(u));
  return new Table(
    rows,
    [Constraint.fill(1), Constraint.length(6), Constraint.length(6)],
    table,
  )
    .withHeader(Row.styled(["unit", "size", "cov"], Style.none().bold().underline()))
    .withHighlight(Style.fore(Color.black).on(Color.cyan))
    .withBlock(
      Block.bordered().withSet(BorderSet.rounded()).withTitle(" table ")
        .withBorderStyle(Style.fore(Color.darkGrey)),
    );
}

function drawWidgets(s: Surface, area: Rect): void {
  const cols = Layout.horizontal([
    Constraint.percentage(30),
    Constraint.percentage(40),
    Constraint.fill(1),
  ]).spacing(1).split(area);

  listArea = cols[0]!;
  buildList().render(s.sub(cols[0]!));
  new Scrollbar(ITEMS.length, cols[0]!.h - 2, list.offset)
    .withStyle(Style.fore(Color.darkGrey))
    .withThumbStyle(Style.fore(Color.yellow))
    .render(s.sub(new Rect(cols[0]!.right - 2, cols[0]!.y + 1, 1, cols[0]!.h - 2)));

  tableArea = cols[1]!;
  buildTable().render(s.sub(cols[1]!));

  const right = Layout.vertical([
    Constraint.length(3),
    Constraint.length(3),
    Constraint.fill(1),
  ]).split(cols[2]!);

  new Gauge(gauge.value)
    .withFillStyle(Style.fore(Color.green))
    .withBlock(Block.bordered().withSet(BorderSet.rounded()).withTitle(" gauge ")
      .withBorderStyle(Style.fore(Color.darkGrey)))
    .render(s.sub(right[0]!));

  const bars: Bar[] = [];
  for (let i = 0; i < 6; i++) {
    bars.push(new Bar(`${i}`, Math.abs(Math.sin(tick + i / 2)) * 100));
  }
  new BarChart(bars)
    .withBarWidth(2)
    .withStyle(Style.fore(Color.magenta))
    .render(s.sub(right[1]!));

  const block = Block.bordered().withSet(BorderSet.double()).withTitle(" sparkline ")
    .withBorderStyle(Style.fore(Color.darkGrey));
  block.render(s.sub(right[2]!));
  new Sparkline(history)
    .withMax(100)
    .withStyle(Style.fore(Color.cyan))
    .render(s.sub(block.inner(right[2]!)));
}

function drawCharts(s: Surface, area: Rect): void {
  const cols = Layout.horizontal([Constraint.percentage(55), Constraint.fill(1)])
    .spacing(1)
    .split(area);

  new Chart(
    [
      Dataset.line("sin", wave, Style.fore(Color.cyan)),
      Dataset.dots("dots", wave.map((p) => [p[0]!, p[1]! * 0.5]), Style.fore(Color.magenta)),
    ],
    Axis.of(0, 60, ["0", "30", "60"]),
    Axis.of(-1, 1, ["-1", "0", "1"]),
  )
    .withBlock(Block.bordered().withSet(BorderSet.thick()).withTitle(" braille + markers ")
      .withBorderStyle(Style.fore(Color.darkGrey)))
    .render(s.sub(cols[0]!));

  const block = Block.bordered().withSet(BorderSet.rounded()).withTitle(" canvas ")
    .withBorderStyle(Style.fore(Color.darkGrey));
  block.render(s.sub(cols[1]!));
  const inner = block.inner(cols[1]!);
  if (!inner.empty) {
    const c = new Canvas(inner.w, inner.h);
    for (let i = 0; i < c.w; i++) {
      const y = (Math.sin(i / 9 + tick * 2) * 0.5 + 0.5) * (c.h - 1);
      c.line(i, c.h / 2, i, y);
    }
    c.render(s.sub(inner), Style.fore(mix(Color.blue, Color.magenta, pulse.value)));
  }
}

function drawText(s: Surface, area: Rect): void {
  const cols = Layout.horizontal([Constraint.percentage(50), Constraint.fill(1)])
    .spacing(1)
    .split(area);

  new Paragraph([
    Line.raw("Wrapping is measured in columns and not in characters, from the same grapheme walk that draws, so a line of CJK wraps at half the character count."),
    Line.raw(""),
    Line.raw("中文 and ⚠️ and 👨‍👩‍👧 and 👍🏽 and 🇩🇪 all take two columns, which is what kitty, foot, wezterm and ghostty render and what fifteen of fifteen width cases pin."),
  ])
    .withWrap(true)
    .withBlock(Block.bordered().withSet(BorderSet.rounded()).withTitle(" paragraph ")
      .withBorderStyle(Style.fore(Color.darkGrey)))
    .render(s.sub(cols[0]!));

  const block = Block.bordered().withSet(BorderSet.rounded()).withTitle(" styles ")
    .withBorderStyle(Style.fore(Color.darkGrey));
  block.render(s.sub(cols[1]!));
  const inner = s.sub(block.inner(cols[1]!));
  const styles: [string, Style][] = [
    ["bold", Style.none().bold()],
    ["dim", Style.none().dim()],
    ["italic", Style.none().italic()],
    ["underline", Style.none().underline()],
    ["double underline", Style.none().doubleUnderline()],
    ["reverse", Style.none().reverse()],
    ["strikeout", Style.none().strikeout()],
    ["overline", Style.none().overline()],
    ["truecolor", Style.fore(rgb(0xff, 0x88, 0x00))],
    ["on a background", Style.fore(Color.black).on(Color.cyan)],
  ];
  for (let i = 0; i < styles.length; i++) {
    inner.text(1, i, styles[i]![0], styles[i]![1]);
  }
}
