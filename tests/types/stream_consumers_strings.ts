// `node:stream/consumers` drains a stream of strings as well as one of bytes,
// which is what node's six take. Two things in the type system make one body
// serve both.
//
// The bound is covariant in the element: `S extends AsyncIterable<string |
// Uint8Array>` is satisfied by an `AsyncIterable<string>`, which is unsound
// for a slot and not for a bound, the body being compiled for the type that
// arrives rather than reading through a reference.
//
// And the chunk is widened before it is asked about. Its own type is the
// concrete one the instantiation brought, so `typeof chunk === "string"` over
// it is a redundant test whose other arm is type-checked all the same; a
// `string | Uint8Array` local is a real union and narrows to both.
import { text, bytes } from "node:stream/consumers";
import { Readable } from "node:stream";

console.log(await text(Readable.from(["a", "b"])));
console.log((await bytes(Readable.from(["hé"]))).length);

async function* mixed(): AsyncGenerator<string | Uint8Array> {
  yield "one ";
  yield new TextEncoder().encode("two");
}
console.log(await text(mixed()));
