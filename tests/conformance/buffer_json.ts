// bun-diverges: bun reports its own allocator's limits rather than node's,
// 4294967296 and 2147483647 against node's 9007199254740991 and 536870888.
// Both are honest about the engine reporting them and they cannot both be
// answered; node is the reference the contract names.
// What `node:buffer` reports about bytes, and the shape a `Buffer` takes in a
// document.
//
// The two limits are node's numbers rather than this allocator's. A program
// reads them to size a chunk before it asks for one, so answering something
// larger would be a promise this cannot keep and something smaller would
// refuse what node allows. They differ by a factor of sixteen because
// `kStringMaxLength` is V8's string rather than the buffer.
//
// The rest is the one place a `Buffer` and a `Uint8Array` write differently.
// They are the same object at run time, so nothing about the bytes could tell
// them apart; what does is the type, which is why the writer decides it where
// the type is known rather than through a member. `JSON.stringify(buf)` is the
// only thing most programs ever reach `toJSON` through, and it is the whole of
// what is observable about the difference.
import { Buffer, isAscii, isUtf8, kMaxLength, kStringMaxLength } from "node:buffer";

console.log("kMaxLength", kMaxLength);
console.log("kStringMaxLength", kStringMaxLength);

const enc = new TextEncoder();
// About the bytes, rather than about what a decode of them would be: a
// sequence that is not UTF-8 is `false` here where decoding it would answer
// replacement characters and say nothing.
console.log("utf8 text ", isUtf8(enc.encode("héllo")));
console.log("utf8 bytes", isUtf8(new Uint8Array([0xff, 0xfe])));
console.log("utf8 empty", isUtf8(new Uint8Array(0)));
console.log("ascii yes ", isAscii(enc.encode("hi there")));
console.log("ascii no  ", isAscii(enc.encode("hé")));
console.log("ascii edge", isAscii(new Uint8Array([0x7f])), isAscii(new Uint8Array([0x80])));

const b = Buffer.from("hi", "utf8");
console.log("alone    ", JSON.stringify(b));
console.log("in object", JSON.stringify({ b: b, n: 1 }));
console.log("in array ", JSON.stringify([b]));
console.log("empty    ", JSON.stringify(Buffer.alloc(0)));

// The same bytes under the other type, which writes the indices as names.
// Both engines print that and it surprises people, which is why it is here
// beside the one that does not.
console.log("uint8    ", JSON.stringify(new Uint8Array([104, 105])));
