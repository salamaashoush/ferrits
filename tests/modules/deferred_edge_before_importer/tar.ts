// Read by `writer.ts` only inside a function, and naming it back for a type,
// so the loader cuts the edge to break the ring. Its constants still have to
// be set before anything above `writer.ts` calls through to it.
import type { Index } from "./writer.ts";

const BLOCK = 512;
const EMPTY = new Uint8Array(0);
console.log("tar evaluated");

export function blocks(bytes: number): Index {
  return { count: Math.ceil(bytes / BLOCK), empty: EMPTY.length };
}
