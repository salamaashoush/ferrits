import * as fs from "node:fs";
import * as dep from "./dep.ts";
import type { Manifest } from "./dep.ts";

let held: typeof import("node:fs") | undefined;
console.log(held === undefined);
if (process.argv.length > 0) held = fs;
if (held) console.log(typeof held.existsSync("/"));

const local: typeof dep = dep;
console.log(local.twice(21));

let loaded: typeof import("./dep.ts") | undefined;
let loading: Promise<typeof import("./dep.ts")> | undefined;
const load = () => (loading ??= import("./dep.ts").then((m) => (loaded = m)));
console.log(loaded === undefined, loaded?.twice(1));
const m = await load();
console.log(m.twice(4), m.VERSION, loaded !== undefined, loaded?.twice(5));

const reads = new Map<string, Promise<Manifest>>();
function reader(source: string): Promise<Manifest> {
  let hit = reads.get(source);
  if (!hit) {
    hit = import("./dep.ts").then((d) => d.read(source));
    reads.set(source, hit);
  }
  return hit;
}
console.log((await reader("x")).name, reads.size, (await reader("x")).name, reads.size);

const maybe = await import("./dep.ts").catch(() => undefined);
console.log(maybe ? maybe.twice(1) : -1);

const WIN = process.platform === "win32";
async function choose(): Promise<number> {
  const here = !WIN && (await import("./dep.ts"));
  if (here) return here.twice(2);
  const there = WIN && (await import("./dep.ts"));
  const n = there && there.twice(3);
  return n ? n : 0;
}
console.log(await choose(), await import("./dep.ts").then(({ twice }) => twice(5)));
