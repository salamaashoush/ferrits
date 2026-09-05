// TypeScript's parameter properties, which declare a field, take a parameter
// and store one into the other. Most classes are written this way.
//
// It is an extension here only in the sense that node cannot run it: its type
// stripping is a strip, and this needs a field emitted that the source does
// not write. `class_param_props.reference.ts` beside this is the same program
// with the fields written out, which is what the engines are given.
class Point {
  constructor(
    public x: number,
    public y: number,
    readonly label: string,
  ) {}
  describe(): string {
    return this.label + "(" + this.x + "," + this.y + ")";
  }
}

class Tagged extends Point {
  constructor(x: number, y: number, public tag: number) {
    super(x, y, "tagged");
  }
  full(): string {
    return this.describe() + "#" + this.tag;
  }
}

const p = new Point(1, 2, "p");
console.log(p.describe(), p.x, p.y, p.label);

const t = new Tagged(3, 4, 9);
console.log(t.full(), t.x, t.tag);

// A parameter property beside a field initialiser and a body that writes to it.
class Counted {
  seen: number = 0;
  constructor(private step: number) {
    this.seen = step * 10;
  }
  next(): number {
    this.seen += this.step;
    return this.seen;
  }
}
const cc = new Counted(3);
console.log(cc.next(), cc.next());

// A default on one, so the constructor is called both ways.
class Ranged {
  constructor(public lo: number = 1, public hi: number = 9) {}
  span(): number {
    return this.hi - this.lo;
  }
}
console.log(new Ranged().span(), new Ranged(2, 20).span());

// They are ordinary own properties, so they enumerate.
console.log(JSON.stringify(new Point(7, 8, "j")));
