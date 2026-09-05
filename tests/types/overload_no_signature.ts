// tsc-rejects: TS2554
// tsllvm-refuses: no signature of this function takes
//
// A call that fits the widest signature and matches none of the declared ones.
// The widest is the entry a closure has, so `(string, number | undefined,
// undefined)` would take this; what refuses it is the set, checked in
// declaration order the way `tsc` checks one, and `tsc` calls the same call
// TS2554.
//
// `examples/conformance/function_values.ts` is the other half: the calls each
// signature does take, running byte for byte as node and bun run them.

interface MakeBody {
  (data: string, status?: number): string;
  (data: string, init?: { code: number }): string;
}

declare const makeBody: MakeBody;
console.log(makeBody("a", 204, 9));
