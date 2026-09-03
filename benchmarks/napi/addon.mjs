// The same program for node, which is what the output is compared against.
import { createRequire } from "node:module";
const { add, shout, isEven, note, boom } = createRequire(import.meta.url)(
  process.argv[2],
);

console.log(add(2, 3));
console.log(shout("hello addon"));
console.log(isEven(4), isEven(7));
note("from typescript");
try {
  boom();
} catch (e) {
  console.log("caught:", e.message);
}
