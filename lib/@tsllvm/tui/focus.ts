// Which widget the keyboard is talking to.
//
// Immediate mode has no widget tree to walk, and that is the whole design: a
// widget here describes a frame and does not remember one, so there is no
// object to hang focus on and no parent to route a key through. What there is
// instead is a name and an order. Every widget that can take the keyboard says
// so while it draws -- its id and the area it drew into -- and this answers
// which of them is current.
//
// The registration is exactly what a retained tree would have kept, and it
// cannot go stale for the same reason nothing else here can: it is rebuilt with
// the frame. A pane that stopped being drawn stops being focusable on the next
// frame without anything having to notice.
import { Rect } from "./geometry.ts";
import { Event } from "./surface.ts";
import { Color, Style } from "./style.ts";

export class Focus {
  #order: string[];
  #areas: Map<string, Rect>;
  #pending: string[];
  #pendingAreas: Map<string, Rect>;
  #current: string;
  #hoverX: number;
  #hoverY: number;

  constructor() {
    this.#order = [];
    this.#areas = new Map<string, Rect>();
    this.#pending = [];
    this.#pendingAreas = new Map<string, Rect>();
    this.#current = "";
    this.#hoverX = -1;
    this.#hoverY = -1;
  }

  /// Called once at the top of a frame.
  ///
  /// It both commits what the last frame registered and starts collecting what
  /// this one will, which is one call rather than two and leaves no window in
  /// which the order is half of each.
  begin(): void {
    if (this.#pending.length > 0) {
      this.#order = this.#pending;
      this.#areas = this.#pendingAreas;
    }
    this.#pending = [];
    this.#pendingAreas = new Map<string, Rect>();
    // Nothing has focus until something asks for it, and the first thing to
    // ask gets it: a program should not have to name its initial focus twice.
    if (this.#current === "" && this.#order.length > 0) {
      this.#current = this.#order[0]!;
    }
  }

  /// "I can take the keyboard, and this is where I am." Answers whether the
  /// keyboard is currently pointed here, which is what decides the border.
  register(id: string, area: Rect): boolean {
    this.#pending.push(id);
    this.#pendingAreas.set(id, area);
    if (this.#current === "") this.#current = id;
    return this.#current === id;
  }

  get current(): string {
    return this.#current;
  }

  is(id: string): boolean {
    return this.#current === id;
  }

  set(id: string): void {
    this.#current = id;
  }

  /// The next one in the order the frame registered them, wrapping. Which is
  /// what tab does, and why the order is the drawing order rather than
  /// something a program has to declare a second time.
  next(): void {
    this.#step(1);
  }
  prev(): void {
    this.#step(-1);
  }

  #step(by: number): void {
    const n = this.#order.length;
    if (n === 0) return;
    let at = this.#order.indexOf(this.#current);
    if (at < 0) at = 0;
    else at = (at + by + n) % n;
    this.#current = this.#order[at]!;
  }

  /// Whichever widget drew under this position, or the empty string.
  at(x: number, y: number): string {
    // Backwards, so the last thing drawn wins: what is on top is what was
    // drawn over what is beneath it, and a click lands on what you can see.
    for (let i = this.#order.length - 1; i >= 0; i--) {
      const id = this.#order[i]!;
      const area = this.#areas.get(id);
      if (area !== undefined && area.contains(x, y)) return id;
    }
    return "";
  }

  /// Where the pointer was last seen, for a widget that highlights under it.
  /// Needs `setInputMode(mode, "hover")`, or the terminal never says.
  get hoverX(): number {
    return this.#hoverX;
  }
  get hoverY(): number {
    return this.#hoverY;
  }

  /// Whether a position is inside the area a given widget last drew into.
  hovering(id: string): boolean {
    const area = this.#areas.get(id);
    return area !== undefined && area.contains(this.#hoverX, this.#hoverY);
  }

  area(id: string): Rect {
    return this.#areas.get(id) ?? new Rect(0, 0, 0, 0);
  }

  /// The part of event handling that belongs to focus rather than to any
  /// widget: tab moves it, shift-tab moves it back, a press puts it under the
  /// pointer, and motion records where the pointer is.
  ///
  /// Answers whether this consumed the event, so a program can write
  /// `if (focus.handle(e)) continue;` and then deal only with what is left.
  handle(e: Event): boolean {
    if (e.isMouse) {
      this.#hoverX = e.x;
      this.#hoverY = e.y;
      if (e.isPress) {
        const hit = this.at(e.x, e.y);
        // A press outside everything focusable leaves focus where it was,
        // which is what a click on a status bar should do.
        if (hit !== "" && hit !== this.#current) {
          this.#current = hit;
          return true;
        }
      }
      return false;
    }
    if (!e.isKey) return false;
    if (e.binding === "tab") {
      this.next();
      return true;
    }
    if (e.binding === "backtab" || e.binding === "shift-tab") {
      this.prev();
      return true;
    }
    return false;
  }
}

/// The border a focused pane wears, and the one it wears otherwise.
///
/// A convention rather than a mechanism: nothing here reads it, and a program
/// that wants a different one passes a different style. It is here because
/// every program needs the pair and picking two colours is not the interesting
/// part of writing one.
export function focusRing(focused: boolean): Style {
  return focused ? Style.fore(Color.cyan) : Style.fore(Color.darkGrey);
}
