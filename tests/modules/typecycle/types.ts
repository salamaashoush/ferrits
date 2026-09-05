import type { Context } from "./context.ts";
import type { Router } from "./router.ts";

export type Handler = (c: Context) => string;
export type Middleware = (c: Context, out: string) => string;
export type Mount = (r: Router) => void;
