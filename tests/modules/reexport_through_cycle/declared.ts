import { ret, other } from "./members.ts";
import { twice } from "./signatures.ts";
export const LIMIT = 3;
export function declared(n: number): number {
  let base: number;
  if (n > 1) base = ret(n);
  else base = other;
  return twice(base) + LIMIT;
}
