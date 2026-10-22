// The context's signatures read `keyof VarMap` while its own file is
// defined, before any file augmenting it is reached.
import { Ctx } from "./index.ts";
import { start } from "./timing.ts";
import { detect } from "./lang.ts";

declare module "./index.ts" {
  interface VarMap {
    user: string;
  }
}

const c = new Ctx();
start(c);
detect(c);
c.set("user", "salama");
console.log(c.get("user").toUpperCase());
const metric = c.get("metric");
metric?.headers.push("db;dur=1");
console.log(metric?.started, JSON.stringify(c.get("metric")?.headers));
console.log(c.get("language").length);
