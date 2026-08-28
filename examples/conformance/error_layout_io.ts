// A file operation that fails throws an `Error` the runtime builds itself, and
// it has to be the object the program would have built. Declaring `MyError`
// makes `Error` polymorphic, which puts a vtable pointer in front of the
// message and moves every offset along; the runtime laid its own out with the
// message at zero, so catching one read eight bytes past an eight-byte
// allocation. That was a bus error on the catch and, once the uncaught printer
// started honouring the real offset, on the report as well.
//
// The compiler hands the layout over at startup and the runtime fills that in.
import { readFileSync } from "node:fs";

class MyError extends Error {
  code: number;
  constructor(m: string, c: number) {
    super(m);
    this.code = c;
  }
}

console.log(new MyError("Error is polymorphic from here on", 1).message);

try {
  readFileSync("/definitely/not/here", "utf8");
  console.log("unreachable");
} catch (e) {
  // Reading `.message` is the access that used to fault, and `instanceof`
  // proves the object really is the program's `Error` rather than a look-alike.
  console.log("caught an Error:", e instanceof Error);
  if (e instanceof Error) console.log("message reads:", e.message.slice(0, 6));
}
export {};
