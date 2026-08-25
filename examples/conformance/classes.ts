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
