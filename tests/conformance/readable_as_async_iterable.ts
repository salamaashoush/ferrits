// An object whose class iterates itself handed where an `AsyncIterable<T>`
// is declared: a `Readable`, a zlib stream piped into, and a class of the
// program's own with a hand-written iterator. Left early, the iterator's
// `return()` runs, as it does for a `for await` over the object itself.
import { Readable } from "node:stream";
import { createGunzip, gzipSync } from "node:zlib";

async function total(source: AsyncIterable<Uint8Array>): Promise<number> {
  let bytes = 0;
  for await (const chunk of source) bytes += chunk.length;
  return bytes;
}

async function first(source: AsyncIterable<Buffer>): Promise<number> {
  for await (const chunk of source) return chunk.length;
  return -1;
}

class CountdownSteps {
  n: number;
  constructor(from: number) {
    this.n = from;
  }
  async next(): Promise<IteratorResult<number, undefined>> {
    return this.n > 0 ? { done: false, value: this.n-- } : { done: true, value: undefined };
  }
  async return(): Promise<IteratorResult<number, undefined>> {
    console.log("countdown closed at", this.n);
    return { done: true, value: undefined };
  }
}

class Countdown {
  from: number;
  constructor(from: number) {
    this.from = from;
  }
  [Symbol.asyncIterator](): CountdownSteps {
    return new CountdownSteps(this.from);
  }
}

async function sum(source: AsyncIterable<number>, stopAt: number): Promise<number> {
  let s = 0;
  for await (const n of source) {
    if (n === stopAt) break;
    s += n;
  }
  return s;
}

const packed = gzipSync(Buffer.alloc(50000, 97));
console.log(await total(Readable.from([packed]).pipe(createGunzip())));
console.log(await total(Readable.from([Buffer.from("abc"), Buffer.from("de")])));
const stream = Readable.from([Buffer.from("xyz"), Buffer.from("w")]);
console.log(await first(stream), stream.destroyed);
try {
  await total(Readable.from([packed.subarray(0, 40)]).pipe(createGunzip()));
} catch (e) {
  console.log("failed:", (e as Error).message);
}
console.log(await sum(new Countdown(5), 0), await sum(new Countdown(5), 2));
