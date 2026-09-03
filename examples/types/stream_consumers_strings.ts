// tsllvm-refuses: declares it extends `AsyncGenerator<Uint8Array>`
//
// `node:stream/consumers` drains a stream of bytes here and node's drains one
// of strings too. One body cannot serve both: the arm for the chunk type an
// instantiation is not is type-checked all the same, and `typeof c ===
// "string"` does not narrow the other to the empty type, so the dead arm is
// what fails rather than the live one.
//
// So the bound is bytes and a stream of strings is a compile error naming it,
// which is the contract: the alternative to a divergence is stopping, and a
// `Uint8Array` built out of something that was never bytes would be one.
import { text } from "node:stream/consumers";
import { Readable } from "node:stream";

console.log(await text(Readable.from(["a", "b"])));
