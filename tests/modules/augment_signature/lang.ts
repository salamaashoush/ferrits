// A base that is an interface of a file the context's own file is defined
// before, so its members are read off its declaration.
import type { Ctx } from "./ctx.ts";

export interface LangVariables {
  language: string;
}

export function detect(c: Ctx) {
  c.set("language", "ar");
}

declare module "./index.ts" {
  interface VarMap extends LangVariables {}
}
