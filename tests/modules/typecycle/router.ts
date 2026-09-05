import type { Mount } from "./types.ts";

class Base {
  routes: string[] = [];
}

class Table extends Base {
  add(path: string): void {
    this.routes.push(path);
  }
}

export { Table as Router };

export function build(m: Mount): Table {
  const r = new Table();
  m(r);
  return r;
}
