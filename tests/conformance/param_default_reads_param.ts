// A parameter's default may read an earlier parameter, which it does before
// the body binding that one has been typed: at the earlier one's declared
// type or its default's, and never `undefined` for one that has a default.
function f(a: string, b = a): string { return b + "!"; }
console.log(f("x"), f("x", "y"));
class C {
  readonly s: string;
  constructor(a: string, b = a) { this.s = a + b; }
}
console.log(new C("p").s, new C("p", "q").s);
function g(n: number, m = n * 2): number { return n + m; }
console.log(g(1), g(1, 5));
function h(a = "z", b = a): string { return b + a; }
console.log(h(), h("m"), h("m", "n"));
function k(p?: string, q = p ?? "none"): string { return q; }
console.log(k(), k("w"));
