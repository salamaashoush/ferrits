// A step answers TypeScript's `IteratorResult`: the variant whose `done` is
// `false` holding the value, and the one whose `done` is `true`. A generator's
// `next()`, an iterator's, an async generator's and a stream reader's `read()`
// all answer it, and a `ReadableStreamReadResult` names the reader's. A truth
// test on a boolean narrows it to the literal, and names destructured out of
// one union narrow together: `const { done, value } = r; if (done) break;`
// leaves `value` the yielded one.
import type { ReadableStreamReadResult } from "node:stream/web";

function* g(): Generator<number> { yield 1; yield 2; }
const it = g();
let r: IteratorResult<number> = it.next();
while (!r.done) { console.log("v", r.value); r = it.next(); }
console.log("done", r.done, r.value);
const arr = [5, 6].values();
const a = arr.next();
console.log(a.done, a.value, arr.next().value, arr.next().done);
async function* ag(): AsyncGenerator<string> { yield "x"; }
const ai = ag();
const s1 = await ai.next();
const s2: IteratorResult<string> = await ai.next();
console.log(s1.done, s1.value, s2.done, s2.value);
const reader = new ReadableStream<string>({ start(c) { c.enqueue("chunk"); c.close(); } }).getReader();
const first: ReadableStreamReadResult<string> = await reader.read();
const second = await reader.read();
console.log(first.done, first.value, second.done, second.value);
const { done, value } = it.next();
console.log(done, value);
const reader2 = new ReadableStream<string>({ start(c) { c.enqueue("a"); c.enqueue("b"); c.close(); } }).getReader();
for (;;) { const { done, value } = await reader2.read(); if (done) break; console.log(value.toUpperCase()); }
async function* ag2(): AsyncGenerator<number> { yield 1; yield 2; }
const it2 = ag2();
while (true) { const { value, done } = await it2.next(); if (done) break; console.log(value + 1); }
function narrowed(r: IteratorResult<number>): void {
  const { done, value } = r;
  if (done) return;
  const d: false | undefined = done;
  console.log(d, value);
}
narrowed({ done: false, value: 1 });
type Figure = { kind: "circle"; r: number } | { kind: "square"; side: number; r: string };
function area(s: Figure): string {
  const { kind, r } = s;
  if (kind === "circle") return `circle ${r * 2}`;
  return `square ${r.toUpperCase()}`;
}
console.log(area({ kind: "circle", r: 2 }), area({ kind: "square", side: 1, r: "x" }));
export {};
