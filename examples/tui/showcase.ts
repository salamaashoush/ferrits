// Every widget `ferrits:tui/widgets` has, on three tabs, animated and driven by
// the keyboard and the pointer. What `benchmarks/tui/scenes/widgets.ts` records
// one frame of, left running so it can be looked at.
//
//   ferrits run examples/tui/showcase.ts
//
// Keys: 1/2/3 or tab to change tab, up/down to move the selection, q to leave.
// The pointer selects a row, sorts a column and picks a tab.
import { performance } from "node:perf_hooks";
import type { Event } from "ferrits:tui/widgets";
import {
  Align, Axis, Bar, BarChart, Block, BorderSet, Borders, Canvas, Chart,
  Checkbox, Clock, Color, Constraint, Dataset, Focus, Gauge, Input, Layout,
  Line, List, ListState, Marker, Menu, MenuItem, Paragraph, Pulse,
  RadioGroup, Rect, Row, Scrollbar, Select, Span, Sparkline, Spinner, Style,
  Surface, Table, Tabs, Terminal, TextArea, Tween, centred, focusRing, mix, rgb,
  Dialog,
} from "ferrits:tui/widgets";

const ITEMS = [
  "alpha", "beta", "gamma", "delta", "epsilon", "zeta", "eta", "theta",
  "iota", "kappa", "lambda", "mu", "nu", "xi", "omicron", "pi",
];
const UNITS = [
  ["core.c", "4.2k", "89%"], ["text.c", "9.1k", "74%"], ["tui.c", "1.3k", "96%"],
  ["net.c", "6.7k", "61%"], ["http.c", "12k", "55%"], ["json.c", "3.9k", "83%"],
  ["regex.c", "2.4k", "91%"], ["fds.c", "1.1k", "78%"],
];
const TABS = ["widgets", "charts", "text", "form"];

// The form controls. Each one holds its own state and none of them reads an
// event: `onKey` and `onMouse` are methods this program calls, below, and every
// binding inside them is a public method beside it. A program that wants
// different keys calls those instead and never calls `onKey` at all.
const name = new Input("");
name.placeholder = "type a name";
const secret = new Input("hunter2");
secret.mask = "*";
const notes = new TextArea("a text area.\nselect with shift+arrows,\nor drag the pointer.");
const wrap = new Checkbox("wrap long lines", true);
const numbers = new Checkbox("show line numbers", false);
const level = new RadioGroup(["debug", "info", "warn", "error"], 1);
const theme = new Select(["tokyonight", "gruvbox", "nord", "everforest"], 0);
const context = new Menu([
  MenuItem.withHint("Copy", "ctrl-c"),
  MenuItem.withHint("Paste", "ctrl-v"),
  MenuItem.separator(),
  MenuItem.disabled("Undo"),
  MenuItem.withHint("Select all", "ctrl-a"),
]);
let lastAction = "";

// A modal. It draws against the whole screen and dims what is behind it, which
// is what "on top" means when there is no compositor: drawn last, over cells it
// blanked first, with everything under it restyled rather than erased.
const confirm = new Dialog(
  "Really?",
  "This dialog is drawn after everything else and\nthe screen behind it is dimmed, not erased.\n\nleft/right or tab to choose, enter to press.",
  ["Cancel", "Delete"],
);

const term = new Terminal().open("hover");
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

const focus = new Focus();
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

  // Commits what the last frame registered as focusable and starts collecting
  // what this one will. Everything that can take the keyboard registers while
  // it draws, so a pane that is not on this tab is not in the tab order.
  focus.begin();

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
    const where = focus.hoverX < 0 ? "" : `  ${focus.hoverX},${focus.hoverY}`;
    s.sub(rows[0]!).aligned(
      0,
      `${spinner.frame} ${Math.round(clock.fps)} fps  ${s.area.w}x${s.area.h}` +
        `  focus:${focus.current}${where}`,
      Style.fore(mix(Color.darkGrey, Color.cyan, pulse.value)),
      Align.right,
      rows[0]!.w,
    );

    const body = rows[1]!;
    if (tab === 0) drawWidgets(s, body);
    else if (tab === 1) drawCharts(s, body);
    else if (tab === 2) drawText(s, body);
    else drawForm(s, body);

    // Last, and against the whole screen rather than a pane: a popup that
    // clipped to whatever opened it would be a popup you cannot read. The
    // order among these three is the layering, and it is the whole of it.
    theme.renderMenu(s);
    context.render(s);
    confirm.render(s);

    const keys = [
      new Span(" 1 2 3 ", Style.fore(Color.black).on(Color.grey)),
      new Span(" tabs  ", Style.fore(Color.grey)),
      new Span(" tab ", Style.fore(Color.black).on(Color.grey)),
      new Span(" focus  ", Style.fore(Color.grey)),
      new Span(" up down ", Style.fore(Color.black).on(Color.grey)),
      new Span(" the focused pane  ", Style.fore(Color.grey)),
      new Span(" click ", Style.fore(Color.black).on(Color.grey)),
      new Span(" focus and select  ", Style.fore(Color.grey)),
      new Span(" m ", Style.fore(Color.black).on(Color.grey)),
      new Span(" modal  ", Style.fore(Color.grey)),
      new Span(" q ", Style.fore(Color.black).on(Color.grey)),
      new Span(" leave", Style.fore(Color.grey)),
    ];
    let x = 0;
    const bar = s.sub(rows[2]!);
    for (const span of keys) x += bar.text(x, 0, span.text, span.style);
  });

  const e = term.waitFor(16);
  if (e === undefined) continue;

  // The popups come first, because an open one owns the keyboard: that is what
  // being open means, and it is a rule this program states rather than one the
  // framework enforces.
  if (confirm.open) {
    if (e.isKey && e.name === "enter") {
      lastAction = confirm.chosen;
      confirm.close();
    } else if (e.isKey) {
      confirm.onKey(e);
    } else {
      const pressed = confirm.onMouse(e);
      if (pressed !== "") lastAction = pressed;
    }
    continue;
  }
  if (context.open) {
    const picked = context.onMouse(e);
    if (picked !== undefined) lastAction = picked.label;
    if (e.isKey) {
      if (e.binding === "enter") {
        lastAction = context.chosen?.label ?? "";
        context.close();
      } else {
        context.onKey(e);
      }
    }
    continue;
  }
  if (theme.isOpen) {
    if (e.isKey) theme.onKey(e);
    else theme.onMouse(e);
    continue;
  }
  // A right-click opens the context menu wherever it happened.
  if (e.isMouse && e.isPress && e.button === "right") {
    context.openAt(e.x, e.y);
    continue;
  }

  // Tab, shift-tab and a press are focus's business before they are any
  // widget's, and hovering is recorded here rather than by whoever cares.
  //
  // This is one line and it is optional. `focus.next()` and `focus.set(id)`
  // are public, so a program that binds focus to `ctrl-n` or to nothing at all
  // simply does not call this.
  const consumed = focus.handle(e);

  // On the form, whatever has the keyboard gets the event first, and only what
  // it did not use falls through to this program's own keys.
  if (tab === 3 && !consumed && formEvent(e)) continue;

  if (e.isKey) {
    const b = e.binding;
    if (b === "q" || b === "escape" || b === "ctrl-c") running = false;
    else if (b === "1") tab = 0;
    else if (b === "2") tab = 1;
    else if (b === "3") tab = 2;
    else if (b === "4") tab = 3;
    else if (b === "m") confirm.show();
    else if (b === "left" && !consumed) tab = (tab + TABS.length - 1) % TABS.length;
    else if (b === "right" && !consumed) tab = (tab + 1) % TABS.length;
    // Everything else goes to whatever has the keyboard, which is the whole
    // point of focus: neither of these two panes has to know the other exists.
    else if (focus.is("list")) {
      if (b === "down" || b === "j") list.move(1, ITEMS.length);
      else if (b === "up" || b === "k") list.move(-1, ITEMS.length);
      else if (b === "home") list.select(0);
      else if (b === "end") list.select(ITEMS.length - 1);
    } else if (focus.is("table")) {
      if (b === "down" || b === "j") table.move(1, UNITS.length);
      else if (b === "up" || b === "k") table.move(-1, UNITS.length);
      else if (b === "home") table.select(0);
      else if (b === "end") table.select(UNITS.length - 1);
    }
  } else if (e.isMouse) {
    const picked = new Tabs(TABS, tab).indexAt(tabsArea, e.x, e.y);
    if (picked >= 0) tab = picked;
    else if (e.isWheel) {
      if (focus.is("table")) table.move(e.wheel * 2, UNITS.length);
      else list.move(e.wheel * 2, ITEMS.length);
    } else if (e.isPress) {
      const row = buildList().rowAt(listArea, e.x, e.y);
      if (row >= 0) list.select(row);
      const trow = buildTable().rowAt(tableArea, e.x, e.y);
      if (trow >= 0) table.select(trow);
    }
  }
}
term.close();

function buildList(): List {
  const on = focus.is("list");
  return List.of(ITEMS, list)
    .withSymbol(on ? "> " : "  ")
    // A pane that does not have the keyboard shows its selection dimmed, so
    // that two selections on the screen are not two claims to be the live one.
    .withHighlight(
      on
        ? Style.fore(Color.black).on(Color.yellow).bold()
        : Style.fore(Color.yellow).dim(),
    )
    .withBlock(
      Block.bordered().withSet(BorderSet.rounded())
        .withTitle(on ? " list * " : " list ")
        .withBorderStyle(focusRing(on)),
    );
}

function buildTable(): Table {
  const on = focus.is("table");
  const rows: Row[] = [];
  for (const u of UNITS) rows.push(Row.of(u));
  return new Table(
    rows,
    [Constraint.fill(1), Constraint.length(6), Constraint.length(6)],
    table,
  )
    .withHeader(Row.styled(["unit", "size", "cov"], Style.none().bold().underline()))
    .withHighlight(
      on ? Style.fore(Color.black).on(Color.cyan) : Style.fore(Color.cyan).dim(),
    )
    .withBlock(
      Block.bordered().withSet(BorderSet.rounded())
        .withTitle(on ? " table * " : " table ")
        .withBorderStyle(focusRing(on)),
    );
}

function drawWidgets(s: Surface, area: Rect): void {
  const cols = Layout.horizontal([
    Constraint.percentage(30),
    Constraint.percentage(40),
    Constraint.fill(1),
  ]).spacing(1).split(area);

  listArea = cols[0]!;
  focus.register("list", cols[0]!);
  buildList().render(s.sub(cols[0]!));
  new Scrollbar(ITEMS.length, cols[0]!.h - 2, list.offset)
    .withStyle(Style.fore(Color.darkGrey))
    .withThumbStyle(Style.fore(Color.yellow))
    .render(s.sub(new Rect(cols[0]!.right - 2, cols[0]!.y + 1, 1, cols[0]!.h - 2)));

  tableArea = cols[1]!;
  focus.register("table", cols[1]!);
  buildTable().render(s.sub(cols[1]!));

  // The row under the pointer, which needs `open("hover")`: without it the
  // terminal reports motion only while a button is held and this never fires.
  const over = buildList().rowAt(listArea, focus.hoverX, focus.hoverY);
  if (over >= 0 && over !== list.selected) {
    const inner = buildList().inner(listArea);
    s.sub(inner).hline(0, over - list.offset, inner.w, " ", Style.none().dim().reverse());
    s.sub(inner).text(2, over - list.offset, ITEMS[over]!, Style.fore(Color.white).dim());
  }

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

/// Hands an event to whichever control has the keyboard. Answers whether it
/// was used, which is what stops `q` quitting while someone is typing a name.
function formEvent(e: Event): boolean {
  if (e.isMouse) {
    if (focus.is("name")) return name.onMouse(e, focus.area("name"));
    if (focus.is("secret")) return secret.onMouse(e, focus.area("secret"));
    if (focus.is("notes")) return notes.onMouse(e, focus.area("notes"));
    if (focus.is("theme")) return theme.onMouse(e);
    if (focus.is("wrap")) return wrap.onMouse(e, focus.area("wrap"));
    if (focus.is("numbers")) return numbers.onMouse(e, focus.area("numbers"));
    if (focus.is("level")) return level.onMouse(e, focus.area("level"));
    return false;
  }
  if (focus.is("name")) return name.onKey(e);
  if (focus.is("secret")) return secret.onKey(e);
  if (focus.is("notes")) return notes.onKey(e);
  if (focus.is("theme")) return theme.onKey(e);
  if (focus.is("wrap")) return wrap.onKey(e);
  if (focus.is("numbers")) return numbers.onKey(e);
  if (focus.is("level")) return level.onKey(e);
  return false;
}

function field(s: Surface, area: Rect, id: string, title: string): Rect {
  const on = focus.register(id, area);
  const block = Block.bordered().withSet(BorderSet.rounded())
    .withTitle(on ? ` ${title} * ` : ` ${title} `)
    .withBorderStyle(focusRing(on));
  block.render(s.sub(area));
  return block.inner(area);
}

function drawForm(s: Surface, area: Rect): void {
  const cols = Layout.horizontal([Constraint.percentage(45), Constraint.fill(1)])
    .spacing(1)
    .split(area);

  const left = Layout.vertical([
    Constraint.length(3),
    Constraint.length(3),
    Constraint.length(3),
    Constraint.fill(1),
  ]).split(cols[0]!);

  name.render(s.sub(field(s, left[0]!, "name", "name")));
  secret.render(s.sub(field(s, left[1]!, "secret", "password")));

  const themeArea = field(s, left[2]!, "theme", "theme");
  theme.render(s.sub(themeArea), focus.is("theme"));

  const boxes = field(s, left[3]!, "wrap", "options");
  wrap.render(s.sub(new Rect(boxes.x, boxes.y, boxes.w, 1)));
  focus.register("numbers", new Rect(boxes.x, boxes.y + 1, boxes.w, 1));
  numbers.render(s.sub(new Rect(boxes.x, boxes.y + 1, boxes.w, 1)));
  const levelArea = new Rect(boxes.x, boxes.y + 3, boxes.w, 4);
  focus.register("level", levelArea);
  s.sub(new Rect(boxes.x, boxes.y + 2, boxes.w, 1))
    .text(0, 0, "level:", Style.fore(Color.grey));
  level.render(s.sub(levelArea));

  const right = Layout.vertical([Constraint.fill(1), Constraint.length(3)]).split(cols[1]!);
  const notesArea = field(s, right[0]!, "notes", "notes");
  notes.render(s.sub(notesArea));
  // The terminal's own cursor, put where the focused field's is, so it blinks
  // in the right place instead of being hidden.
  if (focus.is("notes")) {
    const at = notes.cursorAt(notesArea);
    if (at[0]! >= 0) term.cursor(at[0]!, at[1]!);
  } else if (focus.is("name")) {
    const at = name.cursorAt(focus.area("name"));
    if (at[0]! >= 0) term.cursor(at[0]!, at[1]!);
  }

  const summary = s.sub(right[1]!);
  summary.text(
    0,
    0,
    `${name.value === "" ? "(no name)" : name.value}  ${theme.value}  ${level.options[level.selected]!}` +
      `  wrap=${wrap.checked}  nums=${numbers.checked}`,
    Style.fore(Color.grey),
  );
  summary.text(0, 1, `right-click for a menu${lastAction === "" ? "" : `  ->  ${lastAction}`}`,
    Style.fore(Color.darkGrey));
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
