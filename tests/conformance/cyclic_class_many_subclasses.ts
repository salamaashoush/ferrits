// A class the cycle collector watches, with more subclasses than its release
// names one by one: the release of a base-typed reference goes through the
// vtable, and every subclass's fields are let go.
class Node { parent: Node | undefined = undefined; kids: Node[] = []; kind(): string { return "node"; } }
class A extends Node { a = "a"; kind(): string { return this.a; } }
class B extends Node { b = [1, 2]; kind(): string { return "b" + this.b.length; } }
class C extends Node { c = new Map<string, number>([["x", 1]]); kind(): string { return "c" + this.c.size; } }
class D extends Node { d = { v: "d" }; kind(): string { return this.d.v; } }
class E extends A { e = "e"; kind(): string { return this.a + this.e; } }
class F extends Node { f = 6; kind(): string { return "f" + this.f; } }
function make(i: number): Node {
  switch (i % 7) {
    case 0: return new A(); case 1: return new B(); case 2: return new C();
    case 3: return new D(); case 4: return new E(); case 5: return new F(); default: return new Node();
  }
}
let seen = "";
for (let round = 0; round < 200; round++) {
  const root = make(round);
  for (let i = 0; i < 30; i++) {
    const k = make(i + round);
    k.parent = root;
    root.kids.push(k);
  }
  if (round % 50 === 0) seen += root.kids.map((k) => k.kind()).join("") + "|";
}
console.log(seen.length, seen.slice(0, 80));
