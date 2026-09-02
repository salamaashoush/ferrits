// A sum keeps its member's tag in the low three bits of the word, and a member
// that is a literal type had no way in. The string half was found by
// `tagged_member_for` only when the value still carried its literal type, and
// the value arrives widened; the numeric half had no slot at all, `sum_slots`
// naming `number` and not a set of numeric literals. Either way the value went
// in untagged, and an untagged pointer reads back as tag zero, which is the
// tag reserved for the values that are not there.

type Pattern = readonly [string, number] | "*";
type Code = readonly [string, number] | 204;

const star: "*" = "*";

function pattern(b: boolean): Pattern {
  return b ? star : ["p", 1];
}

function code(b: boolean): Code {
  return b ? 204 : ["c", 2];
}

const p = pattern(true);
console.log(typeof p, p);
if (typeof p === "string") {
  console.log("string", p, p.length, p.toUpperCase());
} else {
  console.log("tuple", p[0], p[1]);
}

const q = pattern(false);
if (typeof q === "string") {
  console.log("string", q);
} else {
  console.log("tuple", q[0], q[1]);
}

const c = code(true);
console.log(typeof c, c);
if (typeof c === "number") {
  console.log("number", c, c + 1);
} else {
  console.log("tuple", c[0]);
}

// Indexing a union, which `tsc` reads as the union of what each member
// answers. Where every member is an array and they agree about the element
// there is one read behind it: an array and a `RegExpMatchArray` are the same
// `TsArray`, `runtime/regex.c` putting one first, so which member the cell
// holds says nothing the load has to know. A union of records is the same
// question with a tag switch behind it and stays refused by name.
function pick(s: string, split: boolean, i: number): string {
  const both = split ? s.split(",") : (s.match(/a(b)/) ?? ["none"]);
  return both[i] ?? "?";
}

console.log(pick("x,y,z", true, 2), pick("x,y,z", true, 9));
console.log(pick("cab", false, 0), pick("cab", false, 1), pick("cab", false, 9));
console.log(pick("zz", false, 0), pick("zz", false, 1));

export {};
