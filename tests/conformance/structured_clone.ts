// `structuredClone`, which is `postMessage`'s copy under its own name.
//
// The same emitted walk and the same refusal, so a value that may cross a port
// is one this can copy. What is checked here is the part a port example cannot
// see on one side: identity, which is what separates a structured clone from a
// deep copy, and the shapes whose copy is a type of its own.

interface Inner {
  a: number;
  b: string;
}

interface Outer {
  id: number;
  name: string;
  tags: string[];
  inner: Inner;
}

interface Node2 {
  n: number;
  next: Node2 | null;
}

const flat: Outer = { id: 1, name: "one", tags: ["x", "y"], inner: { a: 2, b: "two" } };
const copy = structuredClone(flat);
copy.inner.a = 99;
copy.tags[0] = "z";
console.log(copy.id, copy.name, copy.tags.join(","), copy.inner.a, copy.inner.b);
console.log(flat.tags.join(","), flat.inner.a, copy.inner === flat.inner);

// Two fields holding one object clone to two fields holding one copy.
const shared: Inner = { a: 3, b: "three" };
const pair = structuredClone({ left: shared, right: shared });
pair.left.a = 7;
console.log(pair.left === pair.right, pair.right.a, shared.a);

// A value that reaches itself terminates, which a deep copy would not.
const cyclic: Node2 = { n: 1, next: null };
cyclic.next = cyclic;
const round = structuredClone(cyclic);
console.log(round.n, round.next === round);

// Numbers, strings and booleans are their own bytes.
console.log(structuredClone(5), structuredClone("s"), structuredClone(true));

// Tables and sets, key by key.
const m = new Map<string, number>([["a", 1], ["b", 2]]);
const mc = structuredClone(m);
mc.set("c", 3);
console.log(mc.get("a"), mc.size, m.size);
const st = new Set<string>(["p", "q"]);
const sc = structuredClone(st);
sc.add("r");
console.log(sc.has("p"), sc.size, st.size);
const rec: Record<string, number> = { one: 1, two: 2 };
const rc = structuredClone(rec);
rc["three"] = 3;
console.log(rc["one"], Object.keys(rc).join(","), Object.keys(rec).join(","));

// A tuple, and an array of records.
const pair2: [string, number] = ["t", 4];
const tup = structuredClone(pair2);
console.log(tup[0], tup[1]);
const rows = structuredClone([{ a: 1, b: "x" }, { a: 2, b: "y" }]);
console.log(rows.length, rows[1]!.a, rows[1]!.b);

// A `Date` is its instant, and the memo makes two fields holding one date one
// copy.
const when = new Date(86400000);
const dates = structuredClone({ p: when, q: when });
console.log(dates.p.getTime(), dates.p === dates.q, dates.p === when);
console.log(structuredClone(new Date(NaN)).getTime());

// A `bigint` is immutable, so the copy is the value.
const big = 123456789012345678901234567890n;
console.log(structuredClone(big) === big, structuredClone(-7n));

// A `RegExp` copies as its source and its flags, and the copy starts over.
const re = /a(b+)c/g;
re.lastIndex = 3;
const rec2 = structuredClone(re);
console.log(rec2.source, rec2.flags, rec2.lastIndex, rec2 === re);
console.log(rec2.exec("xabbbc")![1]);

// An `Error` arrives as an `Error`: node's clone drops the prototype and keeps
// the name only where it is one the language has a class for.
const err = new Error("boom");
const ec = structuredClone(err);
console.log(ec.message, ec.name, ec === err, ec instanceof Error);

// A buffer's bytes, copied; and a view over one, which copies the buffer and
// views the copy at the same offset.
const buf = new ArrayBuffer(16);
const all = new Uint8Array(buf);
for (let i = 0; i < 16; i++) all[i] = i + 1;
const view = new Uint8Array(buf, 4, 4);
const vc = structuredClone(view);
console.log(vc.byteOffset, vc.byteLength, vc.buffer.byteLength, Array.from(vc).join(","));
vc[0] = 100;
console.log(all[4], vc[0]);

// Two views over one buffer clone to two views over one copy.
const two = structuredClone({ head: new Uint8Array(buf, 0, 4), tail: new Uint8Array(buf, 8, 4) });
two.head[0] = 50;
console.log(two.head.buffer === two.tail.buffer, two.head[0], two.tail[0], all[0]);

// A standalone typed array owns its bytes, so its copy owns a buffer of
// exactly them.
const own = new Float64Array([1.5, 2.5]);
const oc = structuredClone(own);
console.log(oc.byteOffset, oc.buffer.byteLength, oc[1]);

// A `DataView` is the same view with an unaligned read on it.
const dv = new DataView(buf, 2, 8);
const dc = structuredClone(dv);
console.log(dc.byteOffset, dc.byteLength, dc.buffer.byteLength, dc.getUint8(0), dc.getUint16(0));

// An `ArrayBuffer` copies its bytes; a `SharedArrayBuffer` is the one value
// that crosses without being copied.
const ab = structuredClone(buf);
console.log(ab.byteLength, new Uint8Array(ab)[0], buf.byteLength);
const sab = new SharedArrayBuffer(8);
new Uint8Array(sab)[0] = 9;
const sc2 = structuredClone(sab);
new Uint8Array(sc2)[0] = 11;
console.log(sc2.byteLength, new Uint8Array(sab)[0]);

// A `Blob` is immutable, so sharing one would be the copy in everything but
// `===`, which for an object is identity. So the bytes are copied and the two
// fields holding one blob still hold one copy.
const blob = new Blob(["hello ", "world"], { type: "text/plain" });
const bc = structuredClone(blob);
console.log(bc.size, bc.type, bc === blob, await bc.text());
const blobs = structuredClone({ p: blob, q: blob });
console.log(blobs.p === blobs.q, blobs.p.size);

// A transfer list is a move: the walk finds the handed-over buffer where the
// value reaches it, and the sender is left with the detached one.
const moving = new ArrayBuffer(4);
new Uint8Array(moving)[0] = 42;
const moved = structuredClone({ bytes: moving }, { transfer: [moving] });
console.log(moved.bytes.byteLength, new Uint8Array(moved.bytes)[0], moving.byteLength);

// A top-level `await` above needs this file to be a module, and it has nothing
// to import.
export {};
