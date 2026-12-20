// What floats over everything else.
//
// **Layering is draw order.** There is no z-index here and there is no
// compositor: a terminal has one grid of cells, and a thing is "on top" exactly
// when it was drawn last. That is what ratatui does too, and it is not a
// limitation worth hiding -- a program that draws its panes and then its dialog
// has said everything there is to say about which is in front.
//
// What that leaves is the two things draw order alone does not give you, and
// both are here: `Clear` blanks the cells a floating box will cover, because a
// border drawn over a table shows the table through its gaps; and
// `Surface.dim` restyles what is behind without erasing it, which is the only
// way to make the screen recede when nothing can read the characters back.
import { widthOf } from "ferrits:tui";
import { Rect } from "./geometry.ts";
import { Align, Color, Style } from "./style.ts";
import { Surface } from "./surface.ts";
import { Event } from "./surface.ts";
import { Block, BorderSet, Widget } from "./block.ts";

/// The cells of an area, blanked.
///
/// ratatui has this and it is worth having by name rather than as a `fill`
/// somebody remembers to write: the failure it prevents is a popup you can see
/// the table through, which reads as a rendering bug rather than as a missing
/// call.
export class Clear extends Widget {
  style: Style;

  constructor() {
    super();
    this.style = Style.none();
  }

  withStyle(style: Style): Clear {
    this.style = style;
    return this;
  }

  render(s: Surface): void {
    s.fill(" ", this.style);
  }
}

/// A box in the middle of the screen with a message and some buttons.
///
/// It draws against the **whole screen** and not against a pane, which is what
/// makes it modal: a dialog clipped to whatever opened it is a dialog you
/// cannot read. Where it goes is `centred` over that screen, and what it covers
/// is dimmed first.
export class Dialog {
  title: string;
  message: string;
  buttons: string[];
  selected: number;
  open: boolean;
  /// How wide and tall to ask for. The height grows to the message where this
  /// is left at zero.
  width: number;
  height: number;
  style: Style;
  borderStyle: Style;
  buttonStyle: Style;
  selectedStyle: Style;
  /// Whether the screen behind recedes. Off for a dialog that is more of a
  /// popover than a modal.
  dimBehind: boolean;
  #area: Rect;
  #buttonAreas: Rect[];

  constructor(title: string, message: string, buttons: string[]) {
    this.title = title;
    this.message = message;
    this.buttons = buttons;
    this.selected = 0;
    this.open = false;
    this.width = 0;
    this.height = 0;
    this.style = Style.none();
    this.borderStyle = Style.fore(Color.cyan);
    this.buttonStyle = Style.fore(Color.grey);
    this.selectedStyle = Style.fore(Color.black).on(Color.cyan).bold();
    this.dimBehind = true;
    this.#area = new Rect(0, 0, 0, 0);
    this.#buttonAreas = [];
  }

  show(): void {
    this.open = true;
    this.selected = 0;
  }
  close(): void {
    this.open = false;
  }

  move(by: number): void {
    const n = this.buttons.length;
    if (n === 0) return;
    this.selected = (this.selected + by + n) % n;
  }

  get chosen(): string {
    return this.buttons[this.selected] ?? "";
  }

  /// Which button a position is over, or -1. Against the last frame's areas,
  /// because that is where the pointer was pointing.
  buttonAt(x: number, y: number): number {
    for (let i = 0; i < this.#buttonAreas.length; i++) {
      if (this.#buttonAreas[i]!.contains(x, y)) return i;
    }
    return -1;
  }

  /// Whether a position is on the dialog at all, which tells a click that
  /// dismisses it from one that presses a button.
  contains(x: number, y: number): boolean {
    return this.#area.contains(x, y);
  }

  /// Left and right move between buttons, escape closes. `enter` is not handled
  /// here, because what choosing means is the program's and swallowing it would
  /// leave nowhere to say so.
  onKey(e: Event): boolean {
    if (!this.open || !e.isKey) return false;
    const k = e.name;
    if (k === "escape") {
      this.close();
      return true;
    }
    if (k === "left" || k === "up") {
      this.move(-1);
      return true;
    }
    if (k === "right" || k === "down" || k === "tab") {
      this.move(1);
      return true;
    }
    return false;
  }

  /// Answers the button a press chose, or the empty string. A press outside a
  /// modal is swallowed rather than passed through, which is what modal means.
  onMouse(e: Event): string {
    if (!this.open || !e.isMouse) return "";
    const over = this.buttonAt(e.x, e.y);
    if ((e.isHover || e.isDrag) && over >= 0) {
      this.selected = over;
      return "";
    }
    if (!e.isPress) return "";
    if (over < 0) return "";
    this.selected = over;
    this.close();
    return this.buttons[over]!;
  }

  /// The whole screen, not a pane. Draw this last.
  render(screen: Surface): void {
    if (!this.open) return;
    const lines = this.message.split("\n");
    let want = widthOf(this.title) + 4;
    for (const line of lines) want = Math.max(want, widthOf(line) + 4);
    let buttonRow = 0;
    for (const b of this.buttons) buttonRow += widthOf(b) + 4;
    want = Math.max(want, buttonRow + 2);
    const w = Math.min(this.width > 0 ? this.width : want, screen.area.w);
    const h = Math.min(
      this.height > 0 ? this.height : lines.length + (this.buttons.length > 0 ? 4 : 2),
      screen.area.h,
    );
    const area = new Rect(
      screen.area.x + Math.floor((screen.area.w - w) / 2),
      screen.area.y + Math.floor((screen.area.h - h) / 2),
      w,
      h,
    );
    this.#area = area;

    // The screen recedes, then the box's own cells are blanked, then the box.
    // In that order: dimming after the blank would dim the dialog too.
    if (this.dimBehind) screen.dim();
    const view = screen.sub(area);
    new Clear().withStyle(this.style).render(view);

    const block = Block.bordered()
      .withSet(BorderSet.rounded())
      .withTitle(` ${this.title} `)
      .withTitleAlign(Align.centre)
      .withBorderStyle(this.borderStyle);
    block.render(view);
    const inner = view.sub(block.inner(area));
    for (let i = 0; i < lines.length && i < inner.area.h; i++) {
      inner.aligned(i, lines[i]!, this.style, Align.centre, inner.area.w);
    }

    this.#buttonAreas = [];
    if (this.buttons.length === 0) return;
    const row = inner.area.h - 1;
    let x = Math.max(0, Math.floor((inner.area.w - buttonRow) / 2));
    for (let i = 0; i < this.buttons.length; i++) {
      const label = ` ${this.buttons[i]!} `;
      const style = i === this.selected ? this.selectedStyle : this.buttonStyle;
      const used = inner.text(x, row, label, style);
      this.#buttonAreas.push(
        new Rect(inner.area.x + x, inner.area.y + row, used, 1),
      );
      x += used + 2;
    }
  }
}
