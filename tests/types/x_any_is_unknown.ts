// `any` is `unknown` here, which is the same set of values and affords less:
// every operation on one has to be tested for first, so this only ever refuses
// a program tsc accepts. It was refused at the annotation on a judgement about
// diagnostics, and what decided the other way is that a library's public
// surface writes `any` where its own types cannot describe a value: a program
// builds only where the whole reachable set is clean, so one `any` in somebody
// else's `pipe` refused every program that imported it.
//
// `PropertyKey` answers `string`, a number key being its own decimal string
// wherever one is a key at all. `Function` answers the narrowest signature
// that admits a call through one, so a program handing it a typed function is
// refused at the call rather than at the annotation.
function widen(x: any): unknown {
  return x;
}

const held: any = "text";
const back: unknown = held;

function apply(f: Function, a: unknown): unknown {
  return (f as (...args: Array<unknown>) => unknown)(a);
}

function keyed(o: Record<PropertyKey, number>, k: PropertyKey): number {
  return o[k as string] ?? 0;
}

console.log(typeof widen(1));
console.log(typeof back === "string" ? back.toUpperCase() : "?");
console.log(apply((...args: Array<unknown>) => args.length, "abcd"));
console.log(keyed({ a: 1, b: 2 }, "b"));
