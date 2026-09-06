// The exporting half of `g_fn_as_value.ts`.
export function first<A>(xs: ReadonlyArray<A>): A {
  return xs[0]!;
}

export const count = <A>(xs: ReadonlyArray<A>): number => xs.length;
