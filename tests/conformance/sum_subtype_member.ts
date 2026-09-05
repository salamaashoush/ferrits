// A sum keeps its member's tag in the low three bits of the word, and a value
// that belongs under a member by subtyping rather than by equality had no way
// in. `tagged_member_for` asks `Ty::assignable_to` which member a value goes
// under, and that relation did not carry the one subtyping rule the checker's
// own `compatible_inner` has: node's `Buffer` is a `Uint8Array`. So a `Buffer`
// found no member and went in untagged, and an untagged pointer reads back as
// tag zero, which is the tag reserved for the values that are not there.
//
// It answered 0 for the length of an eleven-byte buffer, and leaked it: the
// sum's drop reads the same three bits and released nothing. `node:stream`'s
// file chunks are `Buffer`s, so `lib/node/stream/consumers.ts` widening one into its
// `string | Uint8Array` is how it was found, under the sanitisers rather than
// by a wrong answer, a 200 KB file leaking 200 KB.

import { Buffer } from "node:buffer";

const b = Buffer.from("hello world");

// The assignment, which is the shape the drain writes.
const one: string | Uint8Array = b;
console.log(one.length, typeof one === "string" ? "string" : one[0]);

// The same value read back out under the member's own type. The tag decides
// which arm runs and the pointer is the one that went in, a `Buffer` and a
// `Uint8Array` being one payload with two prototype chains over it.
if (typeof one !== "string") {
  console.log(one.length, one.byteLength, one[4], one[10]);
}

// The return position, where the widening is at the `return` rather than at a
// binding. A ternary rather than one `return` per arm, because that makes the
// value a `string | Buffer` first and asks the second question: a union whose
// member is a subtype of the target's member. The tag is what decides it, and
// two members sharing a slot are the same word in the cell, so `SumRetag`
// renumbers a tag and never moves anything. A member whose slot differed
// would be refused rather than retagged into a cell meaning something else.
function held(bytes: boolean): string | Uint8Array {
  return bytes ? Buffer.from("held") : "held";
}

const r = held(true);
console.log(r.length, typeof r === "string" ? r : r[0]);
console.log(held(false).length);

// An element of an array of the union, which widens at the literal.
const xs: (string | Uint8Array)[] = [Buffer.from("abc"), "de", new Uint8Array(1)];
console.log(xs.map((x) => x.length).join(","));

// And the three ways in agree about what came out, which is what the tag is
// for: a `Buffer` under the `Uint8Array` member is still the bytes it was.
const back = xs[0];
if (back !== undefined && typeof back !== "string") {
  console.log(back[0], back[1], back[2]);
}

// The same widening where neither side is the member's own type: a literal
// under the `string` that collapses it, which is the other pair that shares a
// slot. `tsc` takes this too and it went the same way.
function tag(n: boolean): string | number {
  return n ? 1 : "x";
}

console.log(tag(true), tag(false));
