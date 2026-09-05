// A module-level `const` as a default parameter value, which is what
// `f(n = SIZE)` means and is ordinary TypeScript.
//
// A default runs inside the callee, so a binding it names has to be a module
// global rather than a slot in `main`'s frame. `in_param_default` is what
// marks one captured, and two of the three paths that type a default went
// through it: a declared function's did not, so a default naming a `const`
// that nothing else in the program read was refused by the MIR builder.
const WORD = "hello";
const N = 7;
const LIST: number[] = [1, 2];
function greet(who: string, what: string = WORD, n: number = N): string {
  return what + " " + who + " " + n;
}
console.log(greet("a"), greet("b", "hi"), greet("c", "hi", 2));
class C {
  a: string;
  b: number;
  constructor(a: string = WORD, b: number = N) { this.a = a; this.b = b; }
}
console.log(new C().a, new C().b);
const arrow = (n: number = N): number => n * 2;
console.log(arrow(), arrow(3));
function withList(xs: number[] = LIST): number { return xs.length; }
console.log(withList(), withList([1, 2, 3]));
