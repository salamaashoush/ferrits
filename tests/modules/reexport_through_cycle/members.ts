import { ret, count } from "./signatures.ts";
import { LIMIT, declared } from "./declared.ts";
export const other = 1;
export function local(): number { return count + LIMIT + (declared.length); }
export { ret };
