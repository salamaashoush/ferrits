import { blocks } from "./tar.ts";

export interface Index {
  count: number;
  empty: number;
}
console.log("writer evaluated");

export function unpack(bytes: number): Index {
  return blocks(bytes);
}
