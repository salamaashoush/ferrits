// irreconcilable: node's structured clone drops the prototype and this keeps it.
//
// The one place the copy is not node's, and it is a property of node's
// mechanism rather than of the language. A method in JavaScript lives on a
// prototype *object* the value points at, and the structured clone algorithm
// is defined over a serialisation with no way to name a prototype in the realm
// the copy arrives in: the other thread need not have the class at all. So
// node answers a plain object, `instanceof` is false there and every method is
// gone.
//
// Here the layout is known while compiling and a method is resolved from the
// static type rather than from the value, which is what Rust does and for the
// same reason: nothing per-value carries a method, so a copy of the fields is
// a whole instance. The copy is a `memcpy` and the class comes with it for no
// bytes at all.
//
// A hierarchy takes the same answer `dyn Clone` does in Rust. A walk is
// written from the fields a layout has, and a base's are a prefix of a
// subclass's, so a base-typed copy would leave the rest behind and allocate
// the wrong size. Which class the value *is* is its vtable, which is how the
// release beside it decides too, so the copy tests that first and then runs
// that class's own walk.
import { MessageChannel } from "node:worker_threads";

class Point {
  x: number;
  y: number;
  label: string;
  constructor(x: number, y: number, label: string) {
    this.x = x;
    this.y = y;
    this.label = label;
  }
  dist(): number {
    return this.x * this.x + this.y * this.y;
  }
}

const p = new Point(3, 4, "origin");
const c = structuredClone(p);
console.log(c.x, c.y, c.label);
console.log("a copy, not the same object:", c === p);
// The copy is its own, so writing one leaves the other alone. That half is
// node's answer too.
c.x = 9;
console.log("independent:", p.x, c.x);
// These two are the divergence. node prints `false` and then the message from
// a `TypeError`, because what it handed back has no prototype and so no
// method.
console.log("instanceof:", c instanceof Point);
try {
  console.log("dist:", c.dist());
} catch (e) {
  console.log("dist threw:", (e as Error).message);
}

// The same over a port, which is the same walk: what arrives at the other end
// is a `Point` here and a plain object in node, so the method call is the
// difference again.
const ch = new MessageChannel();
ch.port2.on("message", (q: Point) => {
  console.log("across:", q.x, q.y);
  try {
    console.log("across dist:", q.dist());
  } catch (e) {
    console.log("across dist threw:", (e as Error).message);
  }
  ch.port1.close();
});
ch.port1.postMessage(new Point(6, 8, "sent"));

// A hierarchy, where the copy is the class the value is rather than the one
// the type names. node answers a plain object for every one of them.
class Shape {
  name: string;
  constructor(n: string) {
    this.name = n;
  }
  area(): number {
    return 0;
  }
}

class Circle extends Shape {
  r: number;
  constructor(r: number) {
    super("circle");
    this.r = r;
  }
  area(): number {
    return 3 * this.r * this.r;
  }
}

const shapes: Shape[] = [new Circle(2), new Shape("plain")];
for (const shape of shapes) {
  const copy = structuredClone(shape);
  console.log("shape:", copy.name, copy instanceof Circle);
  try {
    console.log("  area:", copy.area());
  } catch (e) {
    console.log("  area threw:", (e as Error).message);
  }
}
