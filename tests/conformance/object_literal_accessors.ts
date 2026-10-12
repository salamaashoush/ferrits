// `get` and `set` in an object literal: a property whose read and write
// run a function with the object as `this`. Read through the type the
// position names and through the literal's own, written, enumerated,
// written as JSON and printed, beside a plain value of the same type.
export {};

interface Wanted {
  key: string;
  bytes: number;
  index: number[];
}
let reads = 0;
function make(key: string): Wanted {
  let cached: number[] | undefined;
  return {
    key,
    bytes: 0,
    get index(): number[] {
      reads++;
      cached ??= [key.length, reads];
      return cached;
    },
  };
}
const w = make("abc");
console.log(reads, w.index.join(","), w.index.join(","), reads, w.key, w.bytes);
console.log(Object.keys(w).join(","), JSON.stringify(w));
console.log(w);

const counter = {
  n: 0,
  get next() {
    return ++this.n;
  },
  set next(v: number) {
    this.n = v * 10;
  },
  bump(): number {
    return this.next + this.next;
  },
};
console.log(counter.next, counter.next, counter.bump());
counter.next = 5;
console.log(counter.next, Object.keys(counter).join(","), JSON.stringify(counter));
console.log(counter);

const sink = {
  seen: [] as string[],
  set last(v: string) {
    this.seen.push(v);
  },
};
sink.last = "a";
sink.last = "b";
console.log(sink.seen.join(""), JSON.stringify(sink), Object.keys(sink).join(","));
console.log(sink);

const fixed = {
  get answer() {
    return 42;
  },
};
try {
  (fixed as { answer: number }).answer = 1;
} catch (e) {
  console.log(e instanceof TypeError, (e as Error).message);
}
console.log(fixed.answer, fixed);

const many: Wanted[] = [make("x"), { key: "plain", bytes: 1, index: [9] }, make("yy")];
console.log(many.map((m) => m.index[0]).join(","), many.map((m) => m.key).join(","));
