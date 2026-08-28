// A discriminated union of object shapes, tagged by a string literal field.
//
// This is the type `Promise.allSettled` needs and the reason literal types
// came first. A union is a pointer to one of its member layouts, and which one
// it is lives in the `kind` word of the eight bytes before the payload, next
// to the reference count. Nothing but a member of a union pays for that: an
// object of a layout no union names is allocated exactly as it was.
//
// Narrowing on the discriminant is the whole point. `r.status === "fulfilled"`
// makes `r.value` reachable and `r.reason` an error, and after it the reads
// are ordinary field reads at compile-time offsets, so the tag is only ever
// touched to read the discriminant itself and to release the object.
//
// What is deliberately not supported, each a compile error naming itself: a
// union of object types with no discriminant, one with two fields that could
// both be the discriminant, and reading any field but the discriminant before
// narrowing. That last one is because the members are laid out separately, so
// a field they happen to share is not at a shared offset.

type Settled =
  | { status: "fulfilled"; value: number }
  | { status: "rejected"; reason: string };

type Shape =
  | { kind: "circle"; radius: number }
  | { kind: "square"; side: number }
  | { kind: "rect"; w: number; h: number };

function show(r: Settled): string {
  if (r.status === "fulfilled") {
    return "ok:" + r.value;
  } else {
    return "err:" + r.reason;
  }
}

// The negative branch narrows too, to whatever members are left. With two
// members that is the other one.
function isOk(r: Settled): boolean {
  if (r.status === "rejected") {
    return false;
  } else {
    return true;
  }
}

// Three members, so ruling one out leaves a smaller union rather than a single
// layout, and the second test narrows that.
function area(s: Shape): number {
  if (s.kind === "circle") {
    return 3 * s.radius * s.radius;
  } else if (s.kind === "square") {
    return s.side * s.side;
  } else {
    return s.w * s.h;
  }
}

const rs: Settled[] = [
  { status: "fulfilled", value: 1 },
  { status: "rejected", reason: "boom" },
  { status: "fulfilled", value: 3 },
];
for (const r of rs) {
  console.log(show(r), r.status, isOk(r));
}

// The discriminant read off an un-narrowed union, which comes from the tag
// rather than from a field.
console.log(rs.map((r: Settled): string => r.status).join(","));

let oks = 0;
for (const r of rs) {
  if (r.status === "fulfilled") {
    oks = oks + r.value;
  }
}
console.log("sum:", oks);

const shapes: Shape[] = [
  { kind: "circle", radius: 2 },
  { kind: "square", side: 3 },
  { kind: "rect", w: 2, h: 5 },
];
for (const s of shapes) {
  console.log(s.kind, area(s));
}

// Both arms of a conditional answer to the union, so two different members
// join to the union rather than to whichever one came first.
function pick(ok: boolean, i: number): Settled {
  return ok ? { status: "fulfilled", value: i } : { status: "rejected", reason: "r" + i };
}
console.log(show(pick(true, 7)), show(pick(false, 8)));

// Built and released in a loop, so the tag-dispatching release runs many times
// over both layouts. `examples/leaks/rejection_and_all.ts` is the measured
// version of this shape.
let acc = 0;
for (let i = 0; i < 300; i++) {
  const one = pick(i % 2 === 0, i);
  acc = acc + show(one).length + one.status.length;
}
console.log("acc:", acc);
