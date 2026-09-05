// The same program as `class_param_props.ts` with every parameter property
// written out, because node's type stripping refuses the shorthand.
class Point {
  x: number;
  y: number;
  label: string;
  constructor(x: number, y: number, label: string) {
    this.x = x;
    this.y = y;
    this.label = label;
  }
  describe(): string {
    return this.label + "(" + this.x + "," + this.y + ")";
  }
}

class Tagged extends Point {
  tag: number;
  constructor(x: number, y: number, tag: number) {
    super(x, y, "tagged");
    this.tag = tag;
  }
  full(): string {
    return this.describe() + "#" + this.tag;
  }
}

const p = new Point(1, 2, "p");
console.log(p.describe(), p.x, p.y, p.label);

const t = new Tagged(3, 4, 9);
console.log(t.full(), t.x, t.tag);

class Counted {
  seen: number = 0;
  step: number;
  constructor(step: number) {
    this.step = step;
    this.seen = step * 10;
  }
  next(): number {
    this.seen += this.step;
    return this.seen;
  }
}
const cc = new Counted(3);
console.log(cc.next(), cc.next());

class Ranged {
  lo: number;
  hi: number;
  constructor(lo: number = 1, hi: number = 9) {
    this.lo = lo;
    this.hi = hi;
  }
  span(): number {
    return this.hi - this.lo;
  }
}
console.log(new Ranged().span(), new Ranged(2, 20).span());

console.log(JSON.stringify(new Point(7, 8, "j")));
