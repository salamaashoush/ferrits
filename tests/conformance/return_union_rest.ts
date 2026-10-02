// A function whose returns are object literals of different shapes answers
// their union as tsc widens it: each member gains the others' properties as
// optional `undefined`, so a reader may test any of them, and none is an own
// property of a value that never had it. The rest of such a value is the
// union of each member's rest.
export {};

async function run(k: number) {
  if (k === 0) return { blobs: ["a"] };
  if (k === 1) return { index: { files: [1, 2] } };
  return { parts: [3], transfer: [new ArrayBuffer(4)] };
}

function pick(k: number) {
  if (k === 0) return { a: 1, tag: "x" };
  return { b: "two", tag: "y" };
}

for (const k of [0, 1, 2]) {
  const { transfer, ...reply } = await run(k);
  console.log(transfer?.length ?? -1, reply.index?.files.length ?? reply.parts?.length ?? reply.blobs?.length);
  console.log(Object.keys(reply).length, "index" in reply, JSON.stringify(reply));
}

for (const k of [0, 1]) {
  const v = pick(k);
  console.log("a" in v, "b" in v, v.a, v.b, JSON.stringify(v));
  const { tag, ...rest } = v;
  console.log(tag, JSON.stringify(rest), "a" in rest, "b" in rest);
  console.log(v);
}

// The union goes into one layout every member fits, and a destructuring
// assignment reads each part through whichever member is there.
for (const k of [0, 1]) {
  const s: { a?: number; b?: string; tag: string } = pick(k);
  console.log(s.a, s.b, s.tag, "a" in s, JSON.stringify(s));
  let tag: string, a: number, rest: { a?: number; b?: string };
  ({ tag, a = 7, ...rest } = pick(k));
  console.log(tag, a, JSON.stringify(rest));
}
