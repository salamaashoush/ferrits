// The exporting half of `g_arrow_ns.ts`.
export function firstFn<A>(xs: ReadonlyArray<A>): A {
  return xs[0]!;
}

export const firstArrow = <A>(xs: ReadonlyArray<A>): A => xs[0]!;

export const count = <A>(xs: ReadonlyArray<A>): number => xs.length;
