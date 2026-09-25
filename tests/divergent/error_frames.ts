// irreconcilable: no flag reproduces the JavaScript answer here.
//
// A compiled program has no JavaScript frames, so an error's `stack` is the
// header node writes before them and nothing after it. An error therefore
// prints as node prints one whose stack has no frames: `[TypeError: t]`, the
// class named in front where it is not the error's name, and the fields its
// class adds, a `cause` and an aggregate's `errors` after it.
class HttpError extends Error {
  status = 404;
}
class Validation extends Error {
  constructor(message: string) {
    super(message);
    this.name = "Validation";
  }
}
function fail(n: number): void {
  if (n === 0) throw new TypeError("zero");
  if (n === 1) throw new HttpError("missing");
  throw new Validation("bad");
}
for (let i = 0; i < 3; i++) {
  try {
    fail(i);
  } catch (e) {
    console.log(e);
  }
}
console.log(new Error("with cause", { cause: 7 }), [new RangeError("r")]);
console.log(new AggregateError([new Error("a")], "all"));
