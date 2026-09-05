// The class surface, one line of output per thing that can be got wrong.
//
// Five of these answered something other than node's before this file existed,
// and each was silent: a static method returning a number handed back the bits
// of an integer read as a double, a `#private` field's initialiser never ran,
// an overridden getter or setter was reached through the base's, and a class
// with an `abstract` member emitted a module that would not assemble. What
// they had in common is that none of them is reachable from a program that
// does not use that exact member, so a surface nothing exercised carried them.
//
// Parameter properties are not here: node's type stripping refuses them, so
// they are checked against bun in `examples/extensions/class_param_props.ts`.

// --- `this`, including from a lambda written in a method body ---
class Counter {
  #n: number = 0;
  step: number = 2;
  bump(): number {
    this.#n += this.step;
    return this.#n;
  }
  bumpAll(times: number[]): number[] {
    return times.map((t) => this.#n + t * this.step);
  }
  #secret(): number {
    return this.#n * 100;
  }
  reveal(): number {
    const f = () => this.#secret();
    return f();
  }
}
const c = new Counter();
console.log(c.bump(), c.bump());
console.log(c.bumpAll([1, 2, 3]).join(","));
console.log(c.reveal());

// --- accessors, overridden and reached through a base-typed value ---
class Cell {
  protected raw: number = 1;
  get value(): number {
    return this.raw;
  }
  set value(v: number) {
    this.raw = v;
  }
  describe(): string {
    return "cell=" + this.value;
  }
}
class Doubling extends Cell {
  get value(): number {
    return this.raw * 2;
  }
  set value(v: number) {
    this.raw = v + 1;
  }
}
const cells: Cell[] = [new Cell(), new Doubling()];
cells[0]!.value = 5;
cells[1]!.value = 5;
console.log(cells[0]!.value, cells[1]!.value);
console.log(cells[0]!.describe(), cells[1]!.describe());

// --- `super`, for a method and for an accessor ---
class Base {
  label(): string {
    return "base";
  }
  get tag(): string {
    return "B";
  }
}
class Middle extends Base {
  label(): string {
    return "mid(" + super.label() + ")";
  }
  get tag(): string {
    return "M" + super.tag;
  }
}
class Leaf extends Middle {
  label(): string {
    return "leaf(" + super.label() + ")";
  }
  get tag(): string {
    return "L" + super.tag;
  }
}
const chain: Base[] = [new Base(), new Middle(), new Leaf()];
console.log(chain.map((x) => x.label()).join(" "));
console.log(chain.map((x) => x.tag).join(" "));

// --- `abstract`, with the base calling into what the leaf writes ---
abstract class Shape {
  abstract area(): number;
  abstract get name(): string;
  report(): string {
    return this.name + ":" + this.area();
  }
}
class Square extends Shape {
  side: number;
  constructor(side: number) {
    super();
    this.side = side;
  }
  area(): number {
    return this.side * this.side;
  }
  get name(): string {
    return "square";
  }
}
class Circle extends Shape {
  r: number;
  constructor(r: number) {
    super();
    this.r = r;
  }
  area(): number {
    return Math.round(3.14159 * this.r * this.r);
  }
  get name(): string {
    return "circle";
  }
}
const shapes: Shape[] = [new Square(3), new Circle(2)];
console.log(shapes.map((s) => s.report()).join(" "));

// --- statics: methods, fields, `#private` ones, and a block ---
class Registry {
  static #made: number = 0;
  static kind: string = "";
  static {
    Registry.kind = "registry";
  }
  constructor() {
    Registry.#made += 1;
  }
  static count(): number {
    return Registry.#made;
  }
  static describe(): string {
    return Registry.kind + "/" + Registry.count();
  }
}
new Registry();
new Registry();
console.log(Registry.describe());

// A static method answering a number, which is the one type with two
// representations here and was handed back as the wrong one.
class Maths {
  static twice(n: number): number {
    return n * 2;
  }
  static readonly base: number = 10;
}
console.log(Maths.twice(21), Maths.twice(Maths.base) + 1);

// --- inheritance without an override, and `instanceof` ---
class Animal {
  legs: number = 4;
  speak(): string {
    return "...";
  }
}
class Dog extends Animal {
  speak(): string {
    return "woof";
  }
}
class Puppy extends Dog {}
const pets: Animal[] = [new Animal(), new Dog(), new Puppy()];
console.log(pets.map((p) => p.speak()).join(","));
console.log(pets.map((p) => (p instanceof Dog ? 1 : 0)).join(","));
console.log(pets[2]!.legs);

// --- a field whose type comes from its initialiser ---
class Inferred {
  n = 41;
  s = "ok";
  b = true;
  neg = -7;
  sum(): string {
    return this.n + this.s + this.b + this.neg;
  }
}
console.log(new Inferred().sum());
