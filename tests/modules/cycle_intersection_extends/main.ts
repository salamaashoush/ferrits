import { helper } from "./other.ts";

export interface Base {
  verify?: boolean;
  production?: boolean;
}

export interface A extends Base {
  a?: number;
}

export interface B extends Base {
  b?: string;
}

export interface Context {
  options: A & B;
}

export function readOptions(o: Context["options"]): string {
  return `${o.verify ?? false},${o.production ?? false},${o.a ?? 0},${o.b ?? ""}`;
}

console.log(helper({ verify: true, production: false, a: 7, b: "ok" }));
