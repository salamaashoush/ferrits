// A program that writes its own value of another type into a property node's
// system errors carry makes that property an `unknown` on every error, and the
// runtime boxes what it stores there. A bare string in a cell's slot read as
// whatever its low bits tagged it, and was never released.
import { readFileSync } from "node:fs";

class MyError extends Error {
  code: number;
  constructor(m: string, c: number) {
    super(m);
    this.code = c;
  }
}

const mine = new MyError("mine", 7);
console.log(mine.code, mine.message);
try {
  readFileSync("/definitely/not/here", "utf8");
} catch (e) {
  const x = e as NodeJS.ErrnoException;
  console.log(x.code, x.errno, x.syscall, x.path);
}
