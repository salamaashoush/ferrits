// String literal types, and unions of them.
//
// `type Status = "fulfilled" | "rejected"` was `only unions with null and
// undefined are supported` until now, which put it in the way of ordinary code
// long before it blocked `Promise.allSettled`.
//
// A literal type is a `string` in every machine sense, so none of this costs
// anything at run time: the whole of what it buys is that the set of values is
// known, and `"pending"` is rejected where `Status` is wanted. The types are
// erased once checking is over, which is why `join` and `+` and everything
// else that asks whether something is a string keeps working without knowing
// they existed.

type Status = "fulfilled" | "rejected";
type Dir = "up" | "down" | "left" | "right";

function describe(s: Status): string {
  return "status=" + s;
}

// Both arms of a conditional answer to the same context. Typing the second
// against the first made this an error, because the first had already narrowed
// the expected type to `"fulfilled"`.
function pick(ok: boolean): Status {
  return ok ? "fulfilled" : "rejected";
}

interface Row {
  name: string;
  status: Status;
}

const rows: Row[] = [
  { name: "a", status: "fulfilled" },
  { name: "b", status: "rejected" },
];
for (const r of rows) {
  console.log(r.name, describe(r.status));
}

console.log(describe(pick(true)), describe(pick(false)));

// An array of them is an array of strings, so every string method still works.
const all: Status[] = ["fulfilled", "rejected", "fulfilled"];
console.log(all.join(","), all.length, all[0]);

function move(d: Dir): number {
  if (d === "up") return 1;
  if (d === "down") return -1;
  if (d === "left") return -2;
  return 2;
}
console.log(move("up"), move("down"), move("left"), move("right"));

// Reassignment inside the set, and comparison against a member. `pick` hides
// which one it is, because tsc narrows a variable to the literal it was last
// assigned and then calls the other comparison unreachable.
let cur: Status = "fulfilled";
cur = pick(false);
console.log(cur, cur === "rejected", cur === "fulfilled");

// A single-member literal type, which is not a union at all.
const only: "one" = "one";
console.log(only, only.length, only.toUpperCase());

// Combined with the nullish types, which were the only unions before this.
let maybe: Status | null = null;
console.log(maybe ?? "fulfilled");
maybe = "rejected";
console.log(maybe ?? "fulfilled");

// Through a function that takes the wider type, which a literal is assignable
// to but not the other way round.
function shout(s: string): string {
  return s.toUpperCase();
}
console.log(shout(cur), shout(only));

// In a Map, where the literal type is the value.
const seen = new Map<string, Status>();
seen.set("x", "fulfilled");
seen.set("y", "rejected");
console.log(seen.get("x"), seen.get("y"), seen.size);

function tally(ss: Status[]): number {
  let n = 0;
  for (const s of ss) {
    if (s === "fulfilled") n = n + 1;
  }
  return n;
}
console.log(tally(all));

// Built in a loop, so the string the literal type describes is released the
// same way any other string is.
let total = 0;
for (let i = 0; i < 200; i++) {
  const d: Dir = i % 2 === 0 ? "up" : "down";
  total = total + move(d) + d.length;
}
console.log("total:", total);

// `as const` on an object literal, whose properties keep the types they were
// written with. Without the assertion they widen, here and in `tsc` alike, so
// `{ a: "x" }` is `{ a: string }`; with it the table below is a set of nine
// literals rather than `string`, and the alias reading its values is that set.
//
// This is the shape a mime table has. `type Mime = (typeof _mimes)[keyof typeof
// _mimes]` names a `const` declared underneath it, and until the declaration
// pass could answer for an object literal that alias, every annotation naming
// it and every read of the table came out as the `number` an unknown symbol
// answers. Answering the widened shape instead would take every string where
// `tsc` takes these nine.
const _mimes = {
  aac: "audio/aac",
  css: "text/css; charset=utf-8",
  gz: "application/gzip",
  html: "text/html; charset=utf-8",
  json: "application/json",
  mp4: "video/mp4",
  png: "image/png",
  svg: "image/svg+xml",
  "3gp": "video/3gpp",
} as const;

type Mime = (typeof _mimes)[keyof typeof _mimes];
type MimeKey = keyof typeof _mimes;

const one: Mime = "video/mp4";
const key: MimeKey = "png";
console.log(one, key, _mimes.png, _mimes["3gp"]);

// The table read as a record, which is a copy: the layout is a fixed set of
// offsets and a record is a map, so the conversion is what the assignment
// means. Nothing observes the difference, a property the layout does not
// declare being unreadable off the object either way.
const byExt: Record<string, Mime> = _mimes;
console.log(byExt["css"], byExt["nope"]);

// And a record of a narrower value type read as one of a wider, which `tsc`
// allows and which a table of literals needs.
const anyString: Record<string, string> = byExt;
console.log(anyString["json"]);

// A value read out of a record compares with a plain string: comparable is
// what `tsc` asks rather than assignable, and past the absence on either side.
// A literal outside the set is refused here as it is by `tsc`, which calls it
// TS2367, so what this compares against is a `string`.
const stored = byExt["html"];
const wanted: string = "text/html; charset=utf-8";
console.log(stored === wanted, wanted === stored, stored === "video/mp4");

// An optional property the literal left out is absent from the record too,
// which the presence word is what knows: the slot exists either way.
type Partialish = { there: string; missing?: string };
const partial: Partialish = { there: "yes" };
const asRecord: Record<string, string | undefined> = partial;
console.log(asRecord["there"], asRecord["missing"], Object.keys(asRecord).length);

const full: Partialish = { there: "yes", missing: "also" };
const fullRecord: Record<string, string | undefined> = full;
console.log(Object.keys(fullRecord).length, fullRecord["missing"]);
