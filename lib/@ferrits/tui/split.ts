// Windows, and the tree of splits that divides the screen between them.
//
// The layout half of this was already here: `Layout` cuts a `Rect` into slots
// and nests, exactly. What was missing is the tree above it -- which pane holds
// which window, what `:sp` does to it, and which window is to the left of this
// one -- and the answer to the last of those is geometry rather than structure.
//
// **A window is a name and nothing else.** What it holds is the program's:
// this answers where it is and which one is next, and never touches a buffer,
// a cursor or a style. That is the same trade the controls make -- nothing here
// reads an event either -- and it is what lets one buffer sit under two windows
// without this having to know that it does.
import { Constraint, Layout, Rect } from "./geometry.ts";

/// Which way `neighbour` looks.
export const Dir = { left: 0, right: 1, up: 2, down: 3 };

/// A node: a window, or a row or column of them.
///
/// A leaf carries the window's name and no children; a split carries children
/// and no name. There is no flag saying which, because the shape already does
/// and a flag is something that can disagree with it.
class Pane {
  id: string;
  /// Cut down the height, so the children are stacked one above the other,
  /// which is what `:sp` makes and what `Layout.vertical` splits.
  vertical: boolean;
  children: Pane[];
  /// One per child, in cells. Rewritten from the real sizes after every
  /// layout, which is what makes a resize exact: growing a pane by a row is
  /// adding one to a number that is already a row count, and a terminal that
  /// changes size divides the new total in the old proportion.
  weights: number[];

  constructor(id: string, vertical: boolean) {
    this.id = id;
    this.vertical = vertical;
    this.children = [];
    this.weights = [];
  }

  get isLeaf(): boolean {
    return this.children.length === 0;
  }
}

export class Splits {
  #root: Pane;
  #areas: Map<string, Rect>;
  #order: string[];
  #gaps: Rect[];
  /// The split node each gap divides, and which of its children the gap sits
  /// after. A `Rect` alone does not say what is on either side of it, and a
  /// dragged separator has to move exactly those two weights.
  #gapOwner: Pane[];
  #gapIndex: number[];
  /// Cells left between one pane and the next, for the program to draw a
  /// separator in. `separators` says where they are.
  gap: number;

  constructor(id: string) {
    this.#root = new Pane(id, false);
    this.#areas = new Map<string, Rect>();
    this.#order = [id];
    this.#gaps = [];
    this.#gapOwner = [];
    this.#gapIndex = [];
    this.gap = 1;
  }

  /// Every window, in the order the tree holds them, which is the order
  /// `ctrl-w w` walks and the order a program should draw them in.
  get windows(): string[] {
    return this.#order;
  }

  get count(): number {
    return this.#order.length;
  }

  has(id: string): boolean {
    return this.#order.indexOf(id) >= 0;
  }

  /// Where a window was put by the last `layout`.
  area(id: string): Rect {
    return this.#areas.get(id) ?? new Rect(0, 0, 0, 0);
  }

  /// The gaps between panes, for whoever draws the lines in them. Empty when
  /// `gap` is zero.
  get separators(): Rect[] {
    return this.#gaps;
  }

  // ------------------------------------------------------------- layout

  /// Divide an area between the windows. Call once a frame, before drawing.
  layout(area: Rect): void {
    this.#areas = new Map<string, Rect>();
    this.#order = [];
    this.#gaps = [];
    this.#gapOwner = [];
    this.#gapIndex = [];
    this.#place(this.#root, area);
  }

  #place(p: Pane, area: Rect): void {
    if (p.isLeaf) {
      this.#areas.set(p.id, area);
      this.#order.push(p.id);
      return;
    }
    const cs: Constraint[] = [];
    for (let i = 0; i < p.weights.length; i++) {
      cs.push(Constraint.fill(Math.max(1, Math.round(p.weights[i]!))));
    }
    const slots = (p.vertical ? Layout.vertical(cs) : Layout.horizontal(cs))
      .spacing(this.gap)
      .split(area);
    for (let i = 0; i < p.children.length; i++) {
      const slot = slots[i]!;
      // The weight becomes what the slot actually got, so the next resize is
      // in cells and the next terminal size divides this proportion.
      p.weights[i] = p.vertical ? slot.h : slot.w;
      this.#place(p.children[i]!, slot);
      if (this.gap > 0 && i + 1 < p.children.length) {
        this.#gaps.push(
          p.vertical
            ? new Rect(slot.x, slot.bottom, slot.w, this.gap)
            : new Rect(slot.right, slot.y, this.gap, slot.h),
        );
        this.#gapOwner.push(p);
        this.#gapIndex.push(i);
      }
    }
  }

  // -------------------------------------------------------- the tree

  /// A window cut in two. `vertical` stacks the new one below rather than
  /// beside, which is `:sp` against `:vs`. Answers whether `id` was there.
  ///
  /// A split in the same direction as its parent joins that parent rather than
  /// nesting inside it. The sizes come out the same either way; what it buys
  /// is that the panes of one column are siblings, so `ctrl-w =` divides all of
  /// them evenly and closing one hands its rows to the pane beside it rather
  /// than to whichever half of a nested pair happened to contain it.
  split(id: string, vertical: boolean, into: string): boolean {
    if (this.has(into)) return false;
    const parent = this.#parentOf(this.#root, id);
    if (parent === undefined) {
      // The root itself is the window being split.
      if (!this.#root.isLeaf || this.#root.id !== id) return false;
      const a = new Pane(id, false);
      const b = new Pane(into, false);
      this.#root = new Pane("", vertical);
      this.#root.children = [a, b];
      this.#root.weights = [1, 1];
      this.#order.push(into);
      return true;
    }
    const at = this.#indexOf(parent, id);
    if (at < 0) return false;
    if (parent.vertical === vertical) {
      const half = parent.weights[at]! / 2;
      parent.weights[at] = half;
      parent.children.splice(at + 1, 0, new Pane(into, false));
      parent.weights.splice(at + 1, 0, half);
    } else {
      const leaf = parent.children[at]!;
      const holder = new Pane("", vertical);
      holder.children = [leaf, new Pane(into, false)];
      holder.weights = [1, 1];
      parent.children[at] = holder;
    }
    this.#order.push(into);
    return true;
  }

  /// One window gone, its space handed to what was beside it. The last window
  /// cannot be closed: a screen with no window on it is not a state anything
  /// here can draw.
  close(id: string): boolean {
    if (this.count <= 1) return false;
    const parent = this.#parentOf(this.#root, id);
    if (parent === undefined) return false;
    const at = this.#indexOf(parent, id);
    if (at < 0) return false;
    const share = parent.weights[at]!;
    parent.children.splice(at, 1);
    parent.weights.splice(at, 1);
    // What is left takes the space, which is what makes closing feel like
    // undoing the split that made it.
    const to = at < parent.weights.length ? at : parent.weights.length - 1;
    if (to >= 0) parent.weights[to] = parent.weights[to]! + share;
    if (parent.children.length === 1) this.#collapse(this.#root, parent);
    const gone = this.#order.indexOf(id);
    if (gone >= 0) this.#order.splice(gone, 1);
    this.#areas.delete(id);
    return true;
  }

  /// Everything but one, closed. `ctrl-w o`.
  only(id: string): boolean {
    if (!this.has(id)) return false;
    this.#root = new Pane(id, false);
    this.#order = [id];
    return true;
  }

  /// A split with one child left is not a split. Without this a screen that
  /// has been divided and rejoined a few times is a stack of nodes each
  /// holding one thing, and a `:sp` in the middle of it splits the wrong one.
  #collapse(from: Pane, target: Pane): void {
    if (from.isLeaf) return;
    for (let i = 0; i < from.children.length; i++) {
      if (from.children[i] === target) {
        from.children[i] = target.children[0]!;
        return;
      }
      this.#collapse(from.children[i]!, target);
    }
    if (this.#root === target) this.#root = target.children[0]!;
  }

  #parentOf(from: Pane, id: string): Pane | undefined {
    if (from.isLeaf) return undefined;
    for (let i = 0; i < from.children.length; i++) {
      const c = from.children[i]!;
      if (c.isLeaf && c.id === id) return from;
      const deeper = this.#parentOf(c, id);
      if (deeper !== undefined) return deeper;
    }
    return undefined;
  }

  #indexOf(parent: Pane, id: string): number {
    for (let i = 0; i < parent.children.length; i++) {
      const c = parent.children[i]!;
      if (c.isLeaf && c.id === id) return i;
    }
    return -1;
  }

  // ------------------------------------------------------ moving about

  /// Whichever window is under a position, or the empty string.
  at(x: number, y: number): string {
    for (let i = 0; i < this.#order.length; i++) {
      const id = this.#order[i]!;
      if (this.area(id).contains(x, y)) return id;
    }
    return "";
  }

  /// Which separator a position is on, or -1. What a pointer has to know
  /// before it can drag one.
  separatorAt(x: number, y: number): number {
    for (let i = 0; i < this.#gaps.length; i++) {
      if (this.#gaps[i]!.contains(x, y)) return i;
    }
    return -1;
  }

  /// A separator dragged to a position.
  ///
  /// The panes either side take the difference, so the total is unchanged and
  /// nothing else on the screen moves. In cells, because the weights are cells
  /// after a layout: a drag of one column is one column and not a fraction
  /// that rounds back to where it started.
  dragTo(index: number, x: number, y: number): boolean {
    const gap = this.#gaps[index];
    const owner = this.#gapOwner[index];
    const at = this.#gapIndex[index];
    if (gap === undefined || owner === undefined || at === undefined) return false;
    const by = owner.vertical ? y - gap.y : x - gap.x;
    if (by === 0) return true;
    const mine = owner.weights[at]!;
    const theirs = owner.weights[at + 1]!;
    // Neither side may be dragged out of existence: a pane of no cells is one
    // nothing can put the pointer back on to drag it open again.
    const give = Math.max(-(mine - 1), Math.min(theirs - 1, by));
    owner.weights[at] = mine + give;
    owner.weights[at + 1] = theirs - give;
    return true;
  }

  /// The next window in tree order, wrapping. `ctrl-w w`.
  next(id: string): string {
    const n = this.#order.length;
    if (n === 0) return id;
    const at = this.#order.indexOf(id);
    return this.#order[(at < 0 ? 0 : at + 1) % n]!;
  }

  prev(id: string): string {
    const n = this.#order.length;
    if (n === 0) return id;
    const at = this.#order.indexOf(id);
    return this.#order[((at < 0 ? 0 : at) - 1 + n) % n]!;
  }

  /// The window in a direction from a point, or the empty string.
  ///
  /// Geometry and not the tree, because what `ctrl-w l` means is "the window
  /// to the right of where I am looking" and the tree does not know where that
  /// is: two panes can be siblings and not touch, and two that touch can be
  /// cousins. Nearest along the axis wins, and the perpendicular distance
  /// breaks the tie, so a cursor sitting on the row a separator occupies still
  /// finds the pane it is nearest to rather than nothing at all.
  neighbour(id: string, dir: number, x: number, y: number): string {
    const a = this.area(id);
    if (a.empty) return "";
    const px = Math.max(a.x, Math.min(a.right - 1, x));
    const py = Math.max(a.y, Math.min(a.bottom - 1, y));
    let best = "";
    let bestAxis = 0;
    let bestOff = 0;
    for (let i = 0; i < this.#order.length; i++) {
      const other = this.#order[i]!;
      if (other === id) continue;
      const b = this.area(other);
      if (b.empty) continue;
      let axis = 0;
      if (dir === Dir.left) {
        if (b.right > a.x) continue;
        axis = a.x - b.right;
      } else if (dir === Dir.right) {
        if (b.x < a.right) continue;
        axis = b.x - a.right;
      } else if (dir === Dir.up) {
        if (b.bottom > a.y) continue;
        axis = a.y - b.bottom;
      } else {
        if (b.y < a.bottom) continue;
        axis = b.y - a.bottom;
      }
      const off =
        dir === Dir.left || dir === Dir.right
          ? span(py, b.y, b.bottom)
          : span(px, b.x, b.right);
      if (best === "" || axis < bestAxis || (axis === bestAxis && off < bestOff)) {
        best = other;
        bestAxis = axis;
        bestOff = off;
      }
    }
    return best;
  }

  /// A pane grown or shrunk by a number of cells, along the axis its parent
  /// divides. What `ctrl-w +` and `ctrl-w <` do.
  ///
  /// The cells come out of the sibling next to it, so the total is unchanged
  /// and nothing else on the screen moves.
  resize(id: string, vertical: boolean, by: number): boolean {
    const parent = this.#parentOf(this.#root, id);
    if (parent === undefined || parent.vertical !== vertical) return false;
    const at = this.#indexOf(parent, id);
    if (at < 0) return false;
    const other = at + 1 < parent.children.length ? at + 1 : at - 1;
    if (other < 0) return false;
    const mine = parent.weights[at]!;
    const theirs = parent.weights[other]!;
    const give = Math.max(-(mine - 1), Math.min(theirs - 1, by));
    parent.weights[at] = mine + give;
    parent.weights[other] = theirs - give;
    return true;
  }

  /// Every pane the same size, along every axis. `ctrl-w =`.
  balance(): void {
    even(this.#root);
  }
}

/// How far a coordinate is outside a range, and zero inside it.
function span(v: number, lo: number, hi: number): number {
  if (v < lo) return lo - v;
  if (v >= hi) return v - hi + 1;
  return 0;
}

function even(p: Pane): void {
  if (p.isLeaf) return;
  for (let i = 0; i < p.weights.length; i++) {
    p.weights[i] = 1;
    even(p.children[i]!);
  }
}
