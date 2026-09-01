// A generic class is one class per set of type arguments the program writes.
//
// `Box<number>` holds a double where `Box<string>` holds a pointer, so the two
// have different layouts, different vtables and different methods over them.
// Every line here is a thing that decides wrongly if the substitution is done
// once and shared, which is what makes the file worth having: the answers are
// node's, and node has one `Box`.

class Box<T> {
  v: T;
  constructor(v: T) { this.v = v; }
  get(): T { return this.v; }
  set(x: T): void { this.v = x; }
  same(other: Box<T>): boolean { return other.get() === this.v; }
}

const s = new Box<string>("hi");
const n = new Box<number>(2.5);
const a = new Box<string[]>(["x", "y"]);
console.log(s.get(), n.get(), a.get().join("-"));
console.log(s.same(new Box<string>("hi")), n.same(new Box<number>(1)));
n.set(4);
a.set(["p"]);
console.log(n.get(), a.get().join("-"));

// The type argument is read off the constructor where it was not written.
const inferred = new Box(7);
console.log(inferred.get() + 1);

// Two parameters, and a method whose answer is a different instantiation.
class Pair<A, B> {
  #a: A;
  #b: B;
  constructor(a: A, b: B) { this.#a = a; this.#b = b; }
  get first(): A { return this.#a; }
  get second(): B { return this.#b; }
  swap(): Pair<B, A> { return new Pair<B, A>(this.#b, this.#a); }
}
const p = new Pair<string, number>("k", 7);
const q = p.swap();
console.log(p.first, p.second, q.first, q.second);

// A class that holds itself, which is what makes the instantiation a fixpoint
// rather than a substitution.
class Cell<T> {
  value: T;
  next: Cell<T> | null;
  constructor(value: T, next: Cell<T> | null) {
    this.value = value;
    this.next = next;
  }
}
class Stack<T> {
  top: Cell<T> | null = null;
  push(v: T): void { this.top = new Cell<T>(v, this.top); }
  toArray(): T[] {
    const out: T[] = [];
    let c: Cell<T> | null = this.top;
    while (c !== null) {
      out.push(c.value);
      c = c.next;
    }
    return out;
  }
}
const strings = new Stack<string>();
strings.push("a");
strings.push("b");
const numbers = new Stack<number>();
numbers.push(1);
numbers.push(2);
console.log(strings.toArray().join(","), numbers.toArray().join(","));

// A hierarchy: a base with a parameter, a subclass that fixes it, and a
// subclass that keeps it. Every instantiation of a generic base is a class the
// compiler synthesised, and it has to carry a vtable of its own.
abstract class Shape<T> {
  tag: T;
  constructor(tag: T) { this.tag = tag; }
  abstract area(): number;
  describe(): string { return this.tag + "=" + this.area(); }
}
class Square extends Shape<string> {
  side: number;
  constructor(tag: string, side: number) { super(tag); this.side = side; }
  area(): number { return this.side * this.side; }
}
class Unit<T> extends Shape<T> {
  area(): number { return 1; }
  describe(): string { return "unit " + super.describe(); }
}
const shapes: Shape<string>[] = [new Square("sq", 3), new Unit<string>("u")];
for (const sh of shapes) { console.log(sh.describe()); }

// A generic function over a generic class, and a class in a container.
function firstOf<T>(xs: Box<T>[]): T { return xs[0]!.get(); }
console.log(firstOf<string>([s, new Box<string>("z")]));
console.log(firstOf<number>([new Box<number>(9)]));

const byName = new Map<string, Box<number>>();
byName.set("one", new Box<number>(1));
console.log(byName.get("one")!.get());

// Reference semantics are the ones node has: an instance is a pointer.
const alias = s;
alias.set("changed");
console.log(s.get(), alias === s);

// A default type argument, and a constraint.
class Tagged<T extends { name: string } = { name: string }> {
  item: T;
  constructor(item: T) { this.item = item; }
  label(): string { return "<" + this.item.name + ">"; }
}
console.log(new Tagged({ name: "leaf" }).label());
