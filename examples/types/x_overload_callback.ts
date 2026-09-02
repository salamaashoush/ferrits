// A callback argument in an overload set. Its parameter types come from the
// position it is written in, and here that position has one answer per
// signature: nothing says what `t` is until a signature is being tried, so a
// hintless first pass made it a `number` and every member on it an error.
class Ctx {
  name: string;
  constructor(name: string) { this.name = name; }
}

function run(name: string, body: (t: Ctx) => void): void;
function run(name: string, body: (t: Ctx) => Promise<void>): void;
function run(name: string, body: (t: Ctx) => void | Promise<void>): void {
  const ran = body(new Ctx(name));
  void ran;
}

run("plain", (t) => { console.log("ran", t.name); });
run("waited", async (t) => { console.log("ran", t.name); });
