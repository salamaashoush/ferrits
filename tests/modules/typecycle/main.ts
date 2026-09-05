import { build } from "./router.ts";
import type { Router } from "./router.ts";
import { Context, dispatch } from "./context.ts";

const r = build((t: Router) => {
  t.add("/todos");
  t.add("/todos/:id");
});

console.log(r.routes.join(","));
console.log(dispatch((c: Context) => c.text("hi"), (_c: Context, out: string) => out + "!", r.routes[0] ?? "/"));
