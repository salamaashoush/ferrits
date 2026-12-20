// The controls that open over what is already on the screen.
//
// A popup in an immediate-mode renderer is not a window: it is a rectangle
// drawn after everything under it, on the same frame. `Clear` is what makes
// that read -- the cells beneath have to be blanked or the border shows the
// list through it -- and it is the whole of what a "layer" is here.
//
// As everywhere else in this file's neighbours, `onKey` and `onMouse` are
// methods a program calls. A `Select` that should open on `space` rather than
// on `enter` calls `open()` itself.
import { widthOf } from "ferrits:tui";
import { Rect } from "./geometry.ts";
import { Align, Color, Style } from "./style.ts";
import { Surface } from "./surface.ts";
import { Event } from "./surface.ts";

/// An item of a menu: a label, whether it can be chosen, and a hint drawn to
/// the right of it, which is where a key binding goes.
export class MenuItem {
  readonly label: string;
  readonly hint: string;
  readonly enabled: boolean;
  readonly separator: boolean;

  constructor(label: string, hint: string, enabled: boolean, separator: boolean) {
    this.label = label;
    this.hint = hint;
    this.enabled = enabled;
    this.separator = separator;
  }

  static of(label: string): MenuItem {
    return new MenuItem(label, "", true, false);
  }
  static withHint(label: string, hint: string): MenuItem {
    return new MenuItem(label, hint, true, false);
  }
  static disabled(label: string): MenuItem {
    return new MenuItem(label, "", false, false);
  }
  static separator(): MenuItem {
    return new MenuItem("", "", false, true);
  }
}

/// A list that opens at a position: a context menu, a command palette, the
/// body of a `Select`.
///
/// It knows where it was drawn, because a popup is the one thing on the screen
/// whose position is not decided by the layout: a context menu opens where the
/// pointer was, and is nudged back on screen where that would run off it.
export class Menu {
  items: MenuItem[];
  highlighted: number;
  open: boolean;
  /// Where it was asked to open, before being nudged on screen.
  at: Rect;
  style: Style;
  highlightStyle: Style;
  disabledStyle: Style;
  hintStyle: Style;
  borderStyle: Style;
  #area: Rect;

  constructor(items: MenuItem[]) {
    this.items = items;
    this.highlighted = this.#firstEnabled(0, 1);
    this.open = false;
    this.at = new Rect(0, 0, 0, 0);
    this.style = Style.none();
    this.highlightStyle = Style.fore(Color.black).on(Color.cyan);
    this.disabledStyle = Style.fore(Color.darkGrey);
    this.hintStyle = Style.fore(Color.grey);
    this.borderStyle = Style.fore(Color.darkGrey);
    this.#area = new Rect(0, 0, 0, 0);
  }

  #firstEnabled(from: number, by: number): number {
    const n = this.items.length;
    for (let k = 0; k < n; k++) {
      const i = (from + by * k + n * n) % n;
      const item = this.items[i];
      if (item !== undefined && item.enabled && !item.separator) return i;
    }
    return -1;
  }

  /// Open at a point, which is what a right-click gives.
  openAt(x: number, y: number): void {
    this.open = true;
    this.at = new Rect(x, y, this.width, this.height);
    if (this.highlighted < 0) this.highlighted = this.#firstEnabled(0, 1);
  }

  close(): void {
    this.open = false;
  }

  /// Past the separators and the disabled ones, which is what an arrow does.
  move(by: number): void {
    if (this.highlighted < 0) {
      this.highlighted = this.#firstEnabled(0, by);
      return;
    }
    this.highlighted = this.#firstEnabled(this.highlighted + by, by);
  }

  get chosen(): MenuItem | undefined {
    return this.highlighted < 0 ? undefined : this.items[this.highlighted];
  }

  /// The size it wants, which is what a caller placing it needs before it is
  /// drawn: the widest label plus its hint, and a row each, plus the border.
  get width(): number {
    let w = 0;
    for (const item of this.items) {
      const n = widthOf(item.label) + (item.hint === "" ? 0 : widthOf(item.hint) + 3);
      if (n > w) w = n;
    }
    return w + 4;
  }
  get height(): number {
    return this.items.length + 2;
  }

  /// Where a position falls, or -1. Measured against the last frame's area,
  /// because that is where the pointer was actually pointing.
  indexAt(x: number, y: number): number {
    if (!this.#area.contains(x, y)) return -1;
    const i = y - this.#area.y - 1;
    if (i < 0 || i >= this.items.length) return -1;
    const item = this.items[i]!;
    return item.enabled && !item.separator ? i : -1;
  }

  /// Whether a position is inside it at all, which is what tells a click that
  /// dismisses it from a click that chooses.
  contains(x: number, y: number): boolean {
    return this.#area.contains(x, y);
  }

  onKey(e: Event): boolean {
    if (!this.open || !e.isKey) return false;
    // The name rather than `binding`, so a shift-arrow still moves; see the
    // note on `Input.onKey`.
    const b = e.name;
    if (b === "escape") {
      this.close();
      return true;
    }
    if (b === "up" || b === "k") {
      this.move(-1);
      return true;
    }
    if (b === "down" || b === "j") {
      this.move(1);
      return true;
    }
    if (b === "home") {
      this.highlighted = this.#firstEnabled(0, 1);
      return true;
    }
    if (b === "end") {
      this.highlighted = this.#firstEnabled(this.items.length - 1, -1);
      return true;
    }
    // `enter` is not handled here: what choosing means is the program's, and
    // swallowing it would leave nowhere to say so.
    return false;
  }

  /// Answers the item a press chose, or `undefined`. A press outside closes it,
  /// which is what a menu does everywhere.
  onMouse(e: Event): MenuItem | undefined {
    if (!this.open || !e.isMouse) return undefined;
    if (e.isHover || e.isDrag) {
      const over = this.indexAt(e.x, e.y);
      if (over >= 0) this.highlighted = over;
      return undefined;
    }
    if (!e.isPress) return undefined;
    const i = this.indexAt(e.x, e.y);
    if (i < 0) {
      if (!this.contains(e.x, e.y)) this.close();
      return undefined;
    }
    this.highlighted = i;
    this.close();
    return this.items[i];
  }

  /// Drawn last, over whatever is beneath it, and nudged back on screen where
  /// it would have run off. `s` is the whole screen and not a pane: a popup
  /// that clipped to the pane that opened it would be a popup you cannot read.
  render(s: Surface): void {
    if (!this.open) return;
    const w = Math.min(this.width, s.area.w);
    const h = Math.min(this.height, s.area.h);
    const x = Math.max(0, Math.min(this.at.x, s.area.w - w));
    const y = Math.max(0, Math.min(this.at.y, s.area.h - h));
    this.#area = new Rect(x, y, w, h);

    const view = s.sub(this.#area);
    // The cells underneath, blanked. Without this the border is drawn over
    // whatever was there and the gaps show it through.
    view.fill(" ", this.style);

    view.hline(1, 0, w - 2, "─", this.borderStyle);
    view.hline(1, h - 1, w - 2, "─", this.borderStyle);
    view.vline(0, 1, h - 2, "│", this.borderStyle);
    view.vline(w - 1, 1, h - 2, "│", this.borderStyle);
    view.cell(0, 0, "╭", this.borderStyle);
    view.cell(w - 1, 0, "╮", this.borderStyle);
    view.cell(0, h - 1, "╰", this.borderStyle);
    view.cell(w - 1, h - 1, "╯", this.borderStyle);

    for (let i = 0; i < this.items.length && i + 1 < h - 1 + 1; i++) {
      const item = this.items[i]!;
      const row = i + 1;
      if (row >= h - 1) break;
      if (item.separator) {
        view.hline(1, row, w - 2, "─", this.borderStyle);
        continue;
      }
      const on = i === this.highlighted;
      const style = !item.enabled
        ? this.disabledStyle
        : on
          ? this.highlightStyle
          : this.style;
      if (on && item.enabled) view.hline(1, row, w - 2, " ", style);
      view.textIn(2, row, w - 4, item.label, style);
      if (item.hint !== "") {
        const hw = widthOf(item.hint);
        view.textIn(w - 2 - hw, row, hw, item.hint, on ? style : this.hintStyle);
      }
    }
  }
}

/// A closed list that opens into one.
///
/// The popup is a `Menu`, because that is what it is; what `Select` adds is the
/// closed state, the label, and the rule that opening puts the highlight on
/// what is already chosen.
export class Select {
  options: string[];
  selected: number;
  menu: Menu;
  style: Style;
  focusStyle: Style;
  arrow: string;
  #area: Rect;

  constructor(options: string[], selected: number) {
    this.options = options;
    this.selected = selected;
    const items: MenuItem[] = [];
    for (const o of options) items.push(MenuItem.of(o));
    this.menu = new Menu(items);
    this.style = Style.none();
    this.focusStyle = Style.fore(Color.cyan);
    this.arrow = "▾";
    this.#area = new Rect(0, 0, 0, 0);
  }

  get value(): string {
    return this.options[this.selected] ?? "";
  }
  get isOpen(): boolean {
    return this.menu.open;
  }

  open(): void {
    this.menu.highlighted = this.selected;
    // Directly under the closed control, which is where a reader looks.
    this.menu.openAt(this.#area.x, this.#area.y + 1);
  }
  close(): void {
    this.menu.close();
  }

  choose(i: number): void {
    if (i >= 0 && i < this.options.length) this.selected = i;
    this.close();
  }

  onKey(e: Event): boolean {
    if (!e.isKey) return false;
    if (this.menu.open) {
      if (e.name === "enter") {
        this.choose(this.menu.highlighted);
        return true;
      }
      return this.menu.onKey(e);
    }
    const b = e.name;
    if (b === "enter" || b === "space" || b === "down") {
      this.open();
      return true;
    }
    // Closed, the arrows step the value without opening, which is what a
    // keyboard-only pass over a form wants.
    if (b === "left") {
      this.choose(Math.max(0, this.selected - 1));
      return true;
    }
    if (b === "right") {
      this.choose(Math.min(this.options.length - 1, this.selected + 1));
      return true;
    }
    return false;
  }

  onMouse(e: Event): boolean {
    if (!e.isMouse) return false;
    if (this.menu.open) {
      const picked = this.menu.onMouse(e);
      if (picked !== undefined) {
        this.selected = this.options.indexOf(picked.label);
        return true;
      }
      return e.isPress;
    }
    if (e.isPress && this.#area.contains(e.x, e.y)) {
      this.open();
      return true;
    }
    return false;
  }

  /// The closed control. The open list is `renderMenu`, drawn last by the
  /// caller so that it lands over everything rather than under whatever the
  /// layout drew next.
  render(s: Surface, focused: boolean): void {
    this.#area = s.area;
    const style = focused ? this.focusStyle : this.style;
    const w = s.area.w;
    s.hline(0, 0, w, " ", style);
    s.textIn(0, 0, w - 2, this.value, style);
    s.cell(w - 1, 0, this.arrow, style);
  }

  renderMenu(screen: Surface): void {
    this.menu.render(screen);
  }
}

/// A row of menus across the top of the screen.
///
/// `Menu` already opens at a point and nudges itself back on screen, so what
/// this adds is the row: where each title sits, which one is open, and the rule
/// that left and right move between them while one is. The menus are ordinary
/// `Menu`s and a program can reach any of them.
export class MenuBar {
  titles: string[];
  menus: Menu[];
  /// Which title's menu is down, or -1.
  open: number;
  /// Which title the keyboard is on, which is not the same thing: a bar can be
  /// walked with the arrows before anything is opened.
  highlighted: number;
  style: Style;
  titleStyle: Style;
  highlightStyle: Style;
  /// Cells either side of a title.
  padding: number;
  #area: Rect;
  #starts: number[];
  #widths: number[];

  constructor(titles: string[], menus: Menu[]) {
    this.titles = titles;
    this.menus = menus;
    this.open = -1;
    this.highlighted = 0;
    this.style = Style.none();
    this.titleStyle = Style.none();
    this.highlightStyle = Style.fore(Color.black).on(Color.cyan);
    this.padding = 1;
    this.#area = new Rect(0, 0, 0, 0);
    this.#starts = [];
    this.#widths = [];
  }

  get isOpen(): boolean {
    return this.open >= 0;
  }

  /// The menu that is down, or `undefined`.
  get menu(): Menu | undefined {
    return this.open < 0 ? undefined : this.menus[this.open];
  }

  openAt(i: number): void {
    if (i < 0 || i >= this.menus.length) return;
    this.closeAll();
    this.open = i;
    this.highlighted = i;
    const x = this.#starts[i] ?? this.#area.x;
    this.menus[i]!.openAt(x, this.#area.bottom);
  }

  close(): void {
    this.closeAll();
    this.open = -1;
  }

  closeAll(): void {
    for (const m of this.menus) m.close();
  }

  /// The next title, wrapping. Keeps the menu down if one was, which is what a
  /// menu bar does everywhere.
  move(by: number): void {
    const n = this.titles.length;
    if (n === 0) return;
    const to = (this.highlighted + by + n) % n;
    if (this.isOpen) this.openAt(to);
    else this.highlighted = to;
  }

  /// Which title a position is over, or -1.
  titleAt(x: number, y: number): number {
    if (y !== this.#area.y) return -1;
    for (let i = 0; i < this.#starts.length; i++) {
      const at = this.#starts[i]!;
      if (x >= at && x < at + this.#widths[i]!) return i;
    }
    return -1;
  }

  /// Escape closes, left and right move, and the open menu gets everything
  /// else. `enter` is not handled here for the reason `Menu` does not handle
  /// it: what choosing means is the program's.
  onKey(e: Event): boolean {
    if (!e.isKey) return false;
    const k = e.name;
    if (k === "escape" && this.isOpen) {
      this.close();
      return true;
    }
    if (k === "left") {
      this.move(-1);
      return true;
    }
    if (k === "right") {
      this.move(1);
      return true;
    }
    if ((k === "down" || k === "enter") && !this.isOpen) {
      this.openAt(this.highlighted);
      return true;
    }
    const m = this.menu;
    return m === undefined ? false : m.onKey(e);
  }

  /// Answers the item a press chose. A press on a title opens or closes it, a
  /// press anywhere else closes the bar.
  onMouse(e: Event): MenuItem | undefined {
    if (!e.isMouse) return undefined;
    const over = this.titleAt(e.x, e.y);
    if (e.isHover && over >= 0) {
      // Sliding along an open bar changes which menu is down, which is what
      // every menu bar does and what makes one usable with the pointer.
      if (this.isOpen && over !== this.open) this.openAt(over);
      else this.highlighted = over;
      return undefined;
    }
    if (e.isPress && over >= 0) {
      if (this.open === over) this.close();
      else this.openAt(over);
      return undefined;
    }
    const m = this.menu;
    if (m === undefined) return undefined;
    const picked = m.onMouse(e);
    if (!m.open) this.open = -1;
    return picked;
  }

  /// The bar. The menu that is down is `renderMenu`, drawn last by the caller
  /// so it lands over the panes rather than under whatever came next.
  render(s: Surface): void {
    this.#area = s.area;
    this.#starts = [];
    this.#widths = [];
    s.fill(" ", this.style);
    let x = 0;
    for (let i = 0; i < this.titles.length; i++) {
      const label = " ".repeat(this.padding) + this.titles[i]! + " ".repeat(this.padding);
      const w = widthOf(label);
      this.#starts.push(s.area.x + x);
      this.#widths.push(w);
      const on = i === this.open || (!this.isOpen && i === this.highlighted);
      x += s.text(x, 0, label, on ? this.highlightStyle : this.titleStyle);
    }
  }

  renderMenu(screen: Surface): void {
    const m = this.menu;
    if (m !== undefined) m.render(screen);
  }
}
