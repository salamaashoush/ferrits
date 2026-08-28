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
