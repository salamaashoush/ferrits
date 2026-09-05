import type { Handler, Middleware } from "./types.ts";

export class Context {
  path: string;

  constructor(path: string) {
    this.path = path;
  }

  text(body: string): string {
    return `${this.path}: ${body}`;
  }
}

export function dispatch(h: Handler, m: Middleware, path: string): string {
  const c = new Context(path);
  return m(c, h(c));
}
