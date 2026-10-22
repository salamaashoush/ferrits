// A middleware's variables, merged into the context's map through a base
// rather than written out, the way Hono's middleware declare theirs.
import type { Ctx } from "./ctx.ts";

export type TimingVariables = {
  metric?: { headers: string[]; started: number };
};

export function start(c: Ctx) {
  c.set("metric", { headers: [], started: 3 });
}

declare module "./index.ts" {
  interface VarMap extends TimingVariables {}
}
