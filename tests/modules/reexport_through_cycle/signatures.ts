import { LIMIT } from "./declared.ts";
import { other } from "./members.ts";
export let count = 0;
export function twice(n: number): number { return n * 2 + other - 1; }
export function ret(n: number): number { count++; return n * 10 + (LIMIT > 0 ? 0 : 1); }
