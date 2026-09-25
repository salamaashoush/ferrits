// `%o` is `util.inspect` with `showHidden` and `depth: 4`, which this
// wrote as `%O`: an array's `length` and a typed array's five accessors
// come after its elements in brackets, the buffer with only its own length,
// and nesting goes two levels deeper.
import { format } from "node:util";
console.log(format("%o", [1, [2, [3, [4, [5, [6]]]]]]));
console.log(format("%o", { a: { b: { c: { d: { e: { f: 1 } } } } } }));
console.log(format("%o", new Uint8Array(2)));
console.log(format("%o", new Float64Array([1.5])));
console.log(format("%o", [new Uint8Array(1)]));
console.log(format("%o", "str"), format("%o", 5), format("%o", null));
console.log(format("%o", new Map([["a", [1]]])));
console.log(format("%o", new Set([[1]])));
const none: number[] = [];
console.log(format("%o", none), format("%o", [none]));
console.log(format("%o", { arr: [1, 2] }));
console.log(format("%o", [1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20, 21, 22, 23, 24, 25, 26, 27]));
console.log(format("%O", [1, [2, [3, [4]]]]));
const sub = new Uint8Array(new ArrayBuffer(8), 2, 3);
console.log(format("%o", sub));
console.log("%o and %O", [7], [7]);

// A pattern's one own property, `lastIndex`, which a sticky one moves.
console.log("%o", /a/g);
const sticky = /b/y;
sticky.test("b");
console.log("%o", sticky);
console.log("%o", { p: /c/ });
