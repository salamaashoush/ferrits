class Shape {
  name: string = "shape";
  constructor(name: string) { this.name = name; }
  area(): number { return 0; }
  describe(): string { return this.name + " area=" + this.area().toFixed(2); }
}

class Circle extends Shape {
  r: number = 0;
  constructor(r: number) { super("circle"); this.r = r; }
  area(): number { return Math.PI * this.r * this.r; }
}

class Square extends Shape {
  side: number = 0;
  constructor(side: number) { super("square"); this.side = side; }
  area(): number { return this.side * this.side; }
  describe(): string { return "[" + super.describe() + "]"; }
}

const shapes: Shape[] = [new Circle(1), new Square(2), new Shape("plain")];
for (const s of shapes) { console.log(s.describe()); }

class Temp {
  private c: number = 0;
  constructor(c: number) { this.c = c; }
  get celsius(): number { return this.c; }
  set celsius(v: number) { this.c = v; }
  get fahrenheit(): number { return this.c * 9 / 5 + 32; }
}
const t = new Temp(100);
console.log(t.celsius, t.fahrenheit);
t.celsius = 0;
console.log(t.celsius, t.fahrenheit);

// A member whose name a builtin type also has. `length` is the one that reads
// as a builtin wherever it appears, so a class declaring its own was answered
// by the arm that knows a string's and an array's rather than by the class:
// what the name means is decided by the type it is read off and not by the
// name.
class Ring {
  private items: string[] = [];
  get length(): number {
    return this.items.length;
  }
  set length(n: number) {
    while (this.items.length > n) {
      this.items.pop();
    }
  }
  push(v: string): void {
    this.items.push(v);
  }
  size(): number {
    return this.items.length;
  }
}

const ring = new Ring();
ring.push("a");
ring.push("b");
ring.push("c");
console.log(ring.length, ring.size());
ring.length = 1;
console.log(ring.length, "abc".length, [1, 2].length);

// The same name as a field and on an object read structurally.
class Span {
  length = 4;
  name = "span";
}
const span = new Span();
const sized: { length: number } = { length: 9 };
console.log(span.length, span.name, sized.length);
