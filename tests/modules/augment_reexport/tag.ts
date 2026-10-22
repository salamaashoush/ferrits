// Augments the module by the name of the file that re-exports the interface,
// without importing it, which is how a middleware types what it puts on a
// context.
import type { Ctx } from "./ctx.ts";

export function tag(c: Ctx) {
  c.set("user", "salama");
}

declare module "./index.ts" {
  interface VarMap {
    user: string;
  }
}
