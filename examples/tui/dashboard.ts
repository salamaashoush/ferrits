// The frame, from a `Snapshot` and nothing else.
//
// Every widget here is `ferrits:tui/widgets` and every number comes from the
// snapshot, so the same code draws live data and the canned data
// `benchmarks/tui/scenes/monitor.ts` records. What state there is belongs to
// the interface rather than to the machine: which process is selected, which
// column sorts, where the table is scrolled.
import {
  Align, Axis, Bar, BarChart, Block, BorderSet, Borders, Chart, Color,
  Constraint, Dataset, Event, Gauge, Layout, Line, List, ListState, Paragraph,
  Pulse, Rect, Row, Scrollbar, Span, Sparkline, Spinner, Style, Surface, Table,
  Tabs, Tween, Tweens, mix, rgb,
} from "ferrits:tui/widgets";
import { Proc, Snapshot } from "./sysinfo.ts";

const SORTS = ["cpu", "mem", "pid", "name"];

/// The process table's columns, in one place.
///
/// They were written twice, once where the table is drawn and once where a
/// click is answered, which is two lists that can disagree about where a column
/// starts: the header would sort by one and the pointer would be over another.
export const COLUMNS = [
  Constraint.length(7),
  Constraint.fill(1),
  Constraint.length(7),
  Constraint.length(8),
  Constraint.length(5),
  Constraint.length(3),
];

/// Which sort each column asks for, and -1 for the two that ask for none.
const COLUMN_SORT = [2, 3, 0, 1, -1, -1];

/// Where the pointer and the keyboard have left things.
export class Ui {
  tab: number;
  sort: number;
  descending: boolean;
  table: ListState;
  filter: string;
  paused: boolean;
  // The areas the last frame drew into, so a click can be answered against
  // what is actually on the screen rather than against what a fresh layout
  // would have been. They are set by `draw` and read by `click`.
  tabsArea: Rect;
  tableArea: Rect;
  barArea: Rect;

  // What moves between frames. The samples arrive every 700 milliseconds and
  // the frames are drawn thirty times a second, so every meter here is a value
  // easing toward the last sample rather than a step function: without that,
  // a bar that is redrawn twenty times between two readings is redrawn
  // identically twenty times and then jumps.
  cores: Tweens;
  mem: Tween;
  swap: Tween;
  cpu: Tween;
  spinner: Spinner;
  pulse: Pulse;

  constructor() {
    this.tab = 0;
    this.sort = 0;
    this.descending = true;
    this.table = new ListState();
    this.table.select(0);
    this.filter = "";
    this.paused = false;
    this.tabsArea = new Rect(0, 0, 0, 0);
    this.tableArea = new Rect(0, 0, 0, 0);
    this.barArea = new Rect(0, 0, 0, 0);
    // A quarter of a second to close two thirds of the distance, which is
    // about as slow as a meter can be before it stops answering the question.
    this.cores = new Tweens(0.25);
    this.mem = new Tween(0, 0.35);
    this.swap = new Tween(0, 0.35);
    this.cpu = new Tween(0, 0.25);
    this.spinner = Spinner.dots().withStyle(Style.fore(Color.cyan));
    this.pulse = new Pulse(1.6);
  }

  get sortName(): string {
    return SORTS[this.sort]!;
  }

  /// Everything that moves, one frame on.
  ///
  /// `dt` is an argument and not a clock this reads, which is what lets the
  /// same frame be drawn from a fixed delta and recorded: a golden file over a
  /// program that read the time would be a golden file over the weather.
  tick(dt: number, snap: Snapshot): void {
    this.cores.to(snap.cores).tick(dt);
    this.mem.to(snap.memTotal === 0 ? 0 : snap.memUsed / snap.memTotal).tick(dt);
    this.swap.to(snap.swapTotal === 0 ? 0 : snap.swapUsed / snap.swapTotal).tick(dt);
    this.cpu.to(snap.cpu).tick(dt);
    this.spinner.advance(this.paused ? 0 : dt);
    this.pulse.tick(dt);
  }
}

function human(bytes: number): string {
  const units = ["B", "K", "M", "G", "T"];
  let v = bytes;
  let u = 0;
  while (v >= 1024 && u + 1 < units.length) {
    v /= 1024;
    u++;
  }
  return `${v < 10 ? v.toFixed(1) : Math.round(v)}${units[u]!}`;
}

function clock(seconds: number): string {
  const s = Math.floor(seconds);
  const d = Math.floor(s / 86400);
  const h = Math.floor((s % 86400) / 3600);
  const m = Math.floor((s % 3600) / 60);
  return d > 0 ? `${d}d ${h}h ${m}m` : `${h}h ${m}m`;
}

/// A colour that walks from green through amber to red as a fraction rises,
/// which is what makes a wall of numbers readable at a glance.
function heat(fraction: number): number {
  const f = Math.max(0, Math.min(1, fraction));
  if (f < 0.5) {
    const t = f / 0.5;
    return rgb(Math.round(0x4c + (0xe5 - 0x4c) * t), Math.round(0xaf + (0xc0 - 0xaf) * t), Math.round(0x50 * (1 - t) + 0x7b * t));
  }
  const t = (f - 0.5) / 0.5;
  return rgb(Math.round(0xe5 + (0xd7 - 0xe5) * t), Math.round(0xc0 + (0x3a - 0xc0) * t), Math.round(0x7b + (0x49 - 0x7b) * t));
}

function sorted(snap: Snapshot, ui: Ui): Proc[] {
  const want = ui.filter.toLowerCase();
  const kept = want === ""
    ? snap.procs.slice()
    : snap.procs.filter((p) => p.name.toLowerCase().includes(want));
  const key = ui.sortName;
  const dir = ui.descending ? -1 : 1;
  return kept.toSorted((a, b) => {
    if (key === "cpu") return dir * (a.cpu - b.cpu);
    if (key === "mem") return dir * (a.memKb - b.memKb);
    if (key === "pid") return dir * (a.pid - b.pid);
    return dir * (a.name < b.name ? -1 : a.name > b.name ? 1 : 0);
  });
}

function header(ui: Ui): Row {
  const cells: Line[] = [];
  const titles = ["pid", "name", "cpu%", "mem", "thr", "st"];
  const by = ["pid", "name", "cpu", "mem", "", ""];
  for (let i = 0; i < titles.length; i++) {
    const active = by[i] === ui.sortName;
    const mark = active ? (ui.descending ? " v" : " ^") : "";
    cells.push(
      Line.styled(
        titles[i]! + mark,
        active ? Style.fore(Color.cyan).bold().underline() : Style.none().bold(),
      ),
    );
  }
  return new Row(cells, Style.none());
}

/// One frame. Answers nothing; what the next click needs is left on `ui`.
///
/// `dt` is the seconds since the last frame, which is what every meter here
/// moves by. Passing zero draws the frame the samples describe with nothing in
/// flight, which is what a first frame and a recording both want.
export function draw(s: Surface, snap: Snapshot, ui: Ui, dt: number): void {
  ui.tick(dt, snap);
  const rows = Layout.vertical([
    Constraint.length(1),
    Constraint.length(9),
    Constraint.fill(1),
    Constraint.length(1),
  ]).split(s.area);

  // --- the title bar
  ui.tabsArea = rows[0]!;
  const tabs = new Tabs(["overview", "cpu", "network"], ui.tab)
    .withHighlight(Style.fore(Color.black).on(Color.cyan).bold())
    .withStyle(Style.fore(Color.grey));
  tabs.render(s.sub(rows[0]!));
  // The spinner is the only thing on the screen that says the program is still
  // running when nothing else has changed, and it is one cell.
  const mark = ui.paused ? "||" : ui.spinner.frame;
  const right = `${mark} ${snap.host}  up ${clock(snap.uptime)}  load ${snap.load[0]!.toFixed(2)}${ui.paused ? "  [paused]" : ""}`;
  const restStyle = ui.paused
    // A paused meter fades in and out rather than blinking, which the terminal
    // would do at a rate nobody chose and half of them ignore.
    ? Style.fore(mix(Color.darkGrey, Color.yellow, ui.pulse.value))
    : Style.fore(Color.grey);
  s.sub(rows[0]!).aligned(0, right, restStyle, Align.right, rows[0]!.w);

  // --- the meters
  const top = Layout.horizontal([
    Constraint.percentage(38),
    Constraint.percentage(30),
    Constraint.fill(1),
  ]).spacing(1).split(rows[1]!);

  drawCores(s.sub(top[0]!), snap, ui);
  drawMemory(s.sub(top[1]!), snap, ui);
  drawNetwork(s.sub(top[2]!), snap, ui);

  // --- the processes
  ui.tableArea = rows[2]!;
  const list = sorted(snap, ui);
  drawProcesses(s.sub(rows[2]!), list, ui);

  // --- the key line
  ui.barArea = rows[3]!;
  const keys = [
    new Span(" q ", Style.fore(Color.black).on(Color.grey)),
    new Span(" quit  ", Style.fore(Color.grey)),
    new Span(" c/m/p/n ", Style.fore(Color.black).on(Color.grey)),
    new Span(" sort  ", Style.fore(Color.grey)),
    new Span(" space ", Style.fore(Color.black).on(Color.grey)),
    new Span(" pause  ", Style.fore(Color.grey)),
    new Span(" click ", Style.fore(Color.black).on(Color.grey)),
    new Span(" select or sort ", Style.fore(Color.grey)),
  ];
  let x = 0;
  const bar = s.sub(rows[3]!);
  for (const span of keys) x += bar.text(x, 0, span.text, span.style);
}

function drawCores(s: Surface, snap: Snapshot, ui: Ui): void {
  const eased = ui.cores.values;
  const block = Block.bordered()
    .withSet(BorderSet.rounded())
    .withTitle(` cpu ${Math.round(ui.cpu.value * 100)}% `)
    .withBorderStyle(Style.fore(Color.darkGrey));
  block.render(s);
  const inner = s.sub(block.inner(s.area));
  if (inner.area.empty) return;

  // Two columns of cores where there is room for them, which is what makes a
  // sixteen-core machine fit in the same nine rows an eight-core one does.
  const perColumn = Math.max(1, Math.ceil(snap.cores.length / (inner.area.w >= 34 ? 2 : 1)));
  const columns = Math.ceil(snap.cores.length / perColumn);
  const colWidth = Math.floor(inner.area.w / columns);
  for (let i = 0; i < snap.cores.length; i++) {
    const col = Math.floor(i / perColumn);
    const row = i % perColumn;
    if (row >= inner.area.h) continue;
    const x = col * colWidth;
    const busy = eased[i] ?? snap.cores[i]!;
    const label = `${i}`.padStart(2, " ");
    inner.text(x, row, label, Style.fore(Color.darkGrey));
    const history = snap.coreHistory[i] ?? [];
    const sparkW = Math.max(0, colWidth - 9);
    if (sparkW > 0) {
      new Sparkline(history)
        .withMax(100)
        .withStyle(Style.fore(heat(busy)))
        .render(inner.sub(new Rect(inner.area.x + x + 3, inner.area.y + row, sparkW, 1)));
    }
    inner.text(
      x + 3 + sparkW + 1,
      row,
      `${Math.round(busy * 100)}%`.padStart(4, " "),
      Style.fore(heat(busy)),
    );
  }
}

function drawMemory(s: Surface, snap: Snapshot, ui: Ui): void {
  const block = Block.bordered()
    .withSet(BorderSet.rounded())
    .withTitle(" memory ")
    .withBorderStyle(Style.fore(Color.darkGrey));
  block.render(s);
  const inner = s.sub(block.inner(s.area));
  if (inner.area.empty) return;

  const memFraction = ui.mem.value;
  const swapFraction = ui.swap.value;

  inner.text(0, 0, "ram", Style.fore(Color.grey));
  new Gauge(memFraction)
    .withLabel(`${human(snap.memUsed * 1024)} / ${human(snap.memTotal * 1024)}`)
    .withFillStyle(Style.fore(heat(memFraction)))
    .render(inner.sub(new Rect(inner.area.x + 4, inner.area.y, Math.max(0, inner.area.w - 4), 1)));

  inner.text(0, 2, "swp", Style.fore(Color.grey));
  new Gauge(swapFraction)
    .withLabel(snap.swapTotal === 0 ? "none" : `${human(snap.swapUsed * 1024)} / ${human(snap.swapTotal * 1024)}`)
    .withFillStyle(Style.fore(heat(swapFraction)))
    .render(inner.sub(new Rect(inner.area.x + 4, inner.area.y + 2, Math.max(0, inner.area.w - 4), 1)));

  // The four largest by resident size, which is the question a memory panel is
  // actually asked.
  const worst = snap.procs.toSorted((a, b) => b.memKb - a.memKb).slice(0, 4);
  const bars: Bar[] = [];
  for (const p of worst) bars.push(new Bar(p.name.slice(0, 5), p.memKb));
  if (inner.area.h > 4) {
    new BarChart(bars)
      .withBarWidth(Math.max(1, Math.floor((inner.area.w - 3) / 4) - 1))
      .withStyle(Style.fore(Color.blue))
      .render(inner.sub(new Rect(inner.area.x, inner.area.y + 4, inner.area.w, inner.area.h - 4)));
  }
}

function drawNetwork(s: Surface, snap: Snapshot, ui: Ui): void {
  const block = Block.bordered()
    .withSet(BorderSet.rounded())
    .withTitle(` net  ${human(snap.rxRate)}/s down  ${human(snap.txRate)}/s up `)
    .withBorderStyle(Style.fore(Color.darkGrey));
  block.render(s);
  const inner = s.sub(block.inner(s.area));
  if (inner.area.empty) return;

  const source = ui.tab === 1 ? snap.cpuHistory : snap.netHistory;
  let top = 1;
  for (const v of source) top = Math.max(top, v);
  const points: number[][] = [];
  for (let i = 0; i < source.length; i++) points.push([i, source[i]!]);
  if (points.length < 2) {
    inner.aligned(Math.floor(inner.area.h / 2), "sampling", Style.fore(Color.darkGrey), Align.centre, inner.area.w);
    return;
  }
  new Chart(
    [Dataset.line(ui.tab === 1 ? "cpu%" : "B/s", points, Style.fore(Color.cyan))],
    Axis.of(0, points.length - 1, []),
    // Labels run bottom to top, which is the order a chart draws them in: the
    // first is the axis minimum.
    Axis.of(0, top, ["0", ui.tab === 1 ? "100" : human(top)]),
  )
    .withLegend(false)
    .render(inner);
}

function drawProcesses(s: Surface, list: Proc[], ui: Ui): void {
  const block = procBlock()
    .withTitle(` processes  ${list.length}  by ${ui.sortName} `)
    .withBorderStyle(Style.fore(Color.darkGrey));

  const table = procTable(list, ui, block)
    .withHighlight(Style.fore(Color.black).on(Color.cyan));
  table.render(s);

  // The bar down the right of the table, inside the border, which is what says
  // how far into a thousand processes the selection is.
  const inner = block.inner(s.area);
  if (inner.w > 1 && inner.h > 1) {
    new Scrollbar(list.length, inner.h - 1, ui.table.offset)
      .withStyle(Style.fore(Color.darkGrey))
      .withThumbStyle(Style.fore(Color.cyan))
      .render(s.sub(new Rect(inner.x + inner.w - 1, inner.y + 1, 1, inner.h - 1)));
  }
}

/// The table, as both the frame that draws it and the click that reads it need
/// it. One construction, so the two cannot come apart.
function procTable(list: Proc[], ui: Ui, block: Block): Table {
  return new Table(rowsOf(list), COLUMNS, ui.table).withHeader(header(ui)).withBlock(block);
}

/// The block the process table is drawn in. A click needs the same one, because
/// what it takes off the area is the border.
function procBlock(): Block {
  return Block.bordered().withSet(BorderSet.rounded()).withTitle(" processes ");
}

/// The middle of a column, on the screen, for a caller that wants to point at
/// one. `benchmarks/tui/scenes/monitor.ts` replays clicks through this rather
/// than guessing an x, so the scene stays right when a width changes.
export function columnCentre(ui: Ui, column: number): number {
  const table = procTable([], ui, procBlock());
  const inner = table.inner(ui.tableArea);
  const columns = table.columns(ui.tableArea);
  const col = columns[column];
  if (col === undefined) return inner.x;
  return inner.x + col.x + Math.floor(col.w / 2);
}

/// The row the header sits on, on the screen.
export function headerRow(ui: Ui): number {
  return procTable([], ui, procBlock()).inner(ui.tableArea).y;
}

function rowsOf(list: Proc[]): Row[] {
  const out: Row[] = [];
  for (const p of list) {
    out.push(
      new Row(
        [
          Line.raw(`${p.pid}`),
          // The command where there is one, which is what fills a column that
          // is otherwise ninety cells of nothing on a wide terminal, and what
          // tells two `chromium` apart.
          Line.raw(p.command === "" ? p.name : p.command),
          Line.styled(p.cpu.toFixed(1), Style.fore(heat(p.cpu / 100))),
          Line.raw(human(p.memKb * 1024)),
          Line.raw(`${p.threads}`),
          Line.raw(p.state),
        ],
        Style.none(),
      ),
    );
  }
  return out;
}

/// What a key does. Answers false where the program should stop.
export function key(e: Event, ui: Ui, count: number): boolean {
  const b = e.binding;
  if (b === "q" || b === "escape" || b === "ctrl-c") return false;
  if (b === "c") ui.sort = 0;
  else if (b === "m") ui.sort = 1;
  else if (b === "p") ui.sort = 2;
  else if (b === "n") ui.sort = 3;
  else if (b === "r") ui.descending = !ui.descending;
  else if (b === "space") ui.paused = !ui.paused;
  else if (b === "down" || b === "j") ui.table.move(1, count);
  else if (b === "up" || b === "k") ui.table.move(-1, count);
  else if (b === "pagedown") ui.table.move(10, count);
  else if (b === "pageup") ui.table.move(-10, count);
  else if (b === "home") ui.table.select(0);
  else if (b === "end") ui.table.select(count - 1);
  else if (b === "tab") ui.tab = (ui.tab + 1) % 3;
  return true;
}

/// What the pointer does, against the areas the last frame drew into.
///
/// The table answers which row and which column a position is over by repeating
/// the arithmetic it drew with, so a click lands on what is under it however
/// the panes were sized.
export function click(e: Event, ui: Ui, snap: Snapshot): void {
  const list = sorted(snap, ui);
  const table = procTable(list, ui, procBlock());

  if (e.isWheel) {
    ui.table.move(e.wheel * 3, list.length);
    return;
  }
  if (!e.isPress) return;

  const tab = new Tabs(["overview", "cpu", "network"], ui.tab).indexAt(ui.tabsArea, e.x, e.y);
  if (tab >= 0) {
    ui.tab = tab;
    return;
  }

  // A click on the header sorts by that column, and a second click on the same
  // one turns the order round, which is what every table in every file manager
  // does and what a reader tries first.
  if (table.onHeader(ui.tableArea, e.x, e.y)) {
    const column = table.columnAt(ui.tableArea, e.x, e.y);
    const want = column >= 0 && column < COLUMN_SORT.length ? COLUMN_SORT[column]! : -1;
    if (want >= 0) {
      if (want === ui.sort) ui.descending = !ui.descending;
      else ui.sort = want;
    }
    return;
  }

  const row = table.rowAt(ui.tableArea, e.x, e.y);
  if (row >= 0) ui.table.select(row);
}
