import type { Context } from "./main.ts";
import { readOptions } from "./main.ts";

export function helper(opts: Context["options"]): string {
  return readOptions(opts);
}
