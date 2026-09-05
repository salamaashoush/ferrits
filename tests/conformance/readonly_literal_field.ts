class L {
  readonly _tag = "l";
  readonly v: number = 1;
}
class P {
  readonly _tag = "p";
  readonly a: number = 2;
}
type N = L | P;
function f(n: N): number {
  if (n._tag === "l") {
    return n.v;
  }
  return n.a;
}
console.log(f(new L()), f(new P()));
