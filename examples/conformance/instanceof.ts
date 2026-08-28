// tsc-diverges: TS2358 -- `instanceof` is allowed here on a `T | null`, which
// answers false for null. tsc requires the left side be non-nullable first.
// `instanceof` and the narrowing it buys. The hierarchy settles most of these
// at compile time; what is left is an identity test against the vtables of the
// class and everything deriving from it.

class Shape {
  name: string;

  constructor(name: string) {
    this.name = name;
  }

  area(): number {
    return 0;
  }
}

class Circle extends Shape {
  radius: number;

  constructor(radius: number) {
    super("circle");
    this.radius = radius;
  }

  area(): number {
    return 3.5 * this.radius * this.radius;
  }
}

class Rounded extends Circle {
  corners: number;

  constructor(radius: number, corners: number) {
    super(radius);
    this.corners = corners;
  }
}

class Square extends Shape {
  side: number;

  constructor(side: number) {
    super("square");
    this.side = side;
  }

  area(): number {
    return this.side * this.side;
  }
}

function describe(s: Shape): string {
  if (s instanceof Rounded) {
    return "rounded " + s.radius + "/" + s.corners;
  }
  if (s instanceof Circle) {
    return "circle " + s.radius;
  }
  if (s instanceof Square) {
    return "square " + s.side;
  }
  return "plain " + s.name;
}

const shapes: Shape[] = [
  new Circle(2),
  new Square(3),
  new Rounded(1, 4),
  new Shape("bare"),
];
for (const s of shapes) {
  console.log(describe(s), s.area());
}

const c: Shape = new Circle(2);
console.log(c instanceof Shape, c instanceof Circle, c instanceof Square);
console.log(c instanceof Rounded);

// A base-typed value that is a subclass, and a subclass-typed one, which the
// declared type already answers.
const r = new Rounded(5, 6);
console.log(r instanceof Circle, r instanceof Shape, r instanceof Square);

let maybe: Shape | null = null;
console.log(maybe instanceof Circle);
maybe = new Circle(9);
console.log(maybe instanceof Circle, maybe instanceof Shape);
if (maybe instanceof Circle) {
  console.log(maybe.radius);
}
