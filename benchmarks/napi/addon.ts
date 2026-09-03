import { add, shout, isEven, note, boom } from "./addon.node";

console.log(add(2, 3));
console.log(shout("hello addon"));
console.log(isEven(4), isEven(7));
note("from typescript");
try {
  boom();
} catch (e) {
  console.log("caught:", (e as Error).message);
}
