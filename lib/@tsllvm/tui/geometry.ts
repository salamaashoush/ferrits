// Areas, and the solver that divides one.

/// A region of the terminal, in cells. Everything a widget is given is one of
/// these and everything it draws is clipped to it.
export class Rect {
  x: number;
  y: number;
  w: number;
  h: number;

  constructor(x: number, y: number, w: number, h: number) {
    this.x = x;
    this.y = y;
    this.w = w < 0 ? 0 : w;
    this.h = h < 0 ? 0 : h;
  }

  get right(): number {
    return this.x + this.w;
  }
  get bottom(): number {
    return this.y + this.h;
  }
  get empty(): boolean {
    return this.w === 0 || this.h === 0;
  }

  /// The area inside a margin, which is what a border leaves.
  inner(horizontal: number, vertical: number): Rect {
    const w = this.w - 2 * horizontal;
    const h = this.h - 2 * vertical;
    if (w <= 0 || h <= 0) return new Rect(this.x, this.y, 0, 0);
    return new Rect(this.x + horizontal, this.y + vertical, w, h);
  }

  contains(x: number, y: number): boolean {
    return x >= this.x && x < this.right && y >= this.y && y < this.bottom;
  }

  /// The overlap of two areas, empty where they do not meet.
  intersect(other: Rect): Rect {
    const x = Math.max(this.x, other.x);
    const y = Math.max(this.y, other.y);
    const r = Math.min(this.right, other.right);
    const b = Math.min(this.bottom, other.bottom);
    if (r <= x || b <= y) return new Rect(x, y, 0, 0);
    return new Rect(x, y, r - x, b - y);
  }
}

/// How much of the space a slot wants.
///
/// `length` is a fixed number of cells, `percentage` a share of the whole,
/// `min` a floor that grows into whatever is left, `max` a ceiling that shrinks
/// first, and `fill` a weight over everything the rest did not take.
export class Constraint {
  readonly kind: number;
  readonly n: number;

  constructor(kind: number, n: number) {
    this.kind = kind;
    this.n = n;
  }

  static length(cells: number): Constraint {
    return new Constraint(0, cells);
  }
  static percentage(share: number): Constraint {
    return new Constraint(1, share);
  }
  static min(cells: number): Constraint {
    return new Constraint(2, cells);
  }
  static max(cells: number): Constraint {
    return new Constraint(3, cells);
  }
  static fill(weight: number): Constraint {
    return new Constraint(4, weight < 1 ? 1 : weight);
  }
}

const KIND_LENGTH = 0;
const KIND_PERCENTAGE = 1;
const KIND_MIN = 2;
const KIND_MAX = 3;
const KIND_FILL = 4;

/// Cutting an area into slots, down its height or across its width.
///
/// **Not cassowary**, which is what ratatui solves this with, and the
/// difference is worth stating rather than discovering. A general constraint
/// solver answers a system where any slot may be expressed in terms of any
/// other, and pays a simplex pass per frame for it. What a terminal layout
/// actually asks is a total divided in one pass: take what the fixed slots
/// want, hand the remainder to the ones that grow by weight, and shrink the
/// flexible ones in a fixed order when the sum is too large. That is
/// deterministic, allocates one array, and is exact in cells; the cases it
/// cannot express are the ones ratatui's own documentation tells you to avoid.
///
/// The sum is always the whole area. Rounding leftovers go to the last slot
/// that grows, so two layouts of the same area never leave a gap.
export class Layout {
  #constraints: Constraint[];
  #vertical: boolean;
  #spacing: number;

  constructor(vertical: boolean, constraints: Constraint[]) {
    this.#constraints = constraints;
    this.#vertical = vertical;
    this.#spacing = 0;
  }

  static vertical(constraints: Constraint[]): Layout {
    return new Layout(true, constraints);
  }
  static horizontal(constraints: Constraint[]): Layout {
    return new Layout(false, constraints);
  }

  /// Cells left between one slot and the next.
  spacing(cells: number): Layout {
    this.#spacing = cells < 0 ? 0 : cells;
    return this;
  }

  split(area: Rect): Rect[] {
    const cs = this.#constraints;
    const n = cs.length;
    const out: Rect[] = [];
    if (n === 0) return out;

    const total = this.#vertical ? area.h : area.w;
    const gaps = this.#spacing * (n - 1);
    const budget = total - gaps > 0 ? total - gaps : 0;

    const sizes: number[] = [];
    let fixed = 0;
    let weight = 0;
    for (let i = 0; i < n; i++) {
      const c = cs[i]!;
      let want = 0;
      if (c.kind === KIND_LENGTH) want = c.n;
      else if (c.kind === KIND_PERCENTAGE) want = Math.floor((budget * c.n) / 100);
      else if (c.kind === KIND_MIN) want = c.n;
      else if (c.kind === KIND_MAX) want = c.n;
      else weight += c.n;
      if (want < 0) want = 0;
      sizes.push(want);
      fixed += want;
    }

    let spare = budget - fixed;
    if (spare > 0) {
      // What grows: `fill` by its weight first, and `min` shares whatever is
      // still over, which is what makes `min` a floor rather than a length.
      if (weight > 0) {
        let handed = 0;
        let last = -1;
        for (let i = 0; i < n; i++) {
          const c = cs[i]!;
          if (c.kind !== KIND_FILL) continue;
          const take = Math.floor((spare * c.n) / weight);
          sizes[i] = sizes[i]! + take;
          handed += take;
          last = i;
        }
        // The rounding remainder, so the slots always add up to the area.
        if (last >= 0) sizes[last] = sizes[last]! + (spare - handed);
        spare = 0;
      } else {
        const growers: number[] = [];
        for (let i = 0; i < n; i++) {
          if (cs[i]!.kind === KIND_MIN) growers.push(i);
        }
        if (growers.length > 0) {
          const each = Math.floor(spare / growers.length);
          for (let k = 0; k < growers.length; k++) {
            sizes[growers[k]!] = sizes[growers[k]!]! + each;
          }
          sizes[growers[growers.length - 1]!] =
            sizes[growers[growers.length - 1]!]! + (spare - each * growers.length);
          spare = 0;
        } else {
          // Nothing asked to grow, so the last slot takes what is left rather
          // than leaving a hole nothing owns.
          sizes[n - 1] = sizes[n - 1]! + spare;
          spare = 0;
        }
      }
    } else if (spare < 0) {
      // Oversubscribed. Shrink in the order that surprises least: what was
      // asked for as a ceiling goes first, then a share of the whole, then a
      // floor, and a fixed length only when there is nothing else left.
      let over = -spare;
      const order = [KIND_MAX, KIND_FILL, KIND_PERCENTAGE, KIND_MIN, KIND_LENGTH];
      for (let k = 0; k < order.length && over > 0; k++) {
        for (let i = n - 1; i >= 0 && over > 0; i--) {
          if (cs[i]!.kind !== order[k]!) continue;
          const give = Math.min(sizes[i]!, over);
          sizes[i] = sizes[i]! - give;
          over -= give;
        }
      }
    }

    let at = this.#vertical ? area.y : area.x;
    for (let i = 0; i < n; i++) {
      const s = sizes[i]!;
      out.push(
        this.#vertical
          ? new Rect(area.x, at, area.w, s)
          : new Rect(at, area.y, s, area.h),
      );
      at += s + this.#spacing;
    }
    return out;
  }
}

/// The middle of an area, at a size, which is what a dialog wants.
export function centred(area: Rect, w: number, h: number): Rect {
  const cw = Math.min(w, area.w);
  const ch = Math.min(h, area.h);
  return new Rect(
    area.x + Math.floor((area.w - cw) / 2),
    area.y + Math.floor((area.h - ch) / 2),
    cw,
    ch,
  );
}
