// The exporting half of `f_module_const_call.ts`.
export const inc = (x: number): number => x + 1;

export const twice: (x: number) => number = (x) => x * 2;

export function decl(x: number): number {
  return x - 1;
}
