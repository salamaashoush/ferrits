// A member read off an `any` is the member the value holds: a class
// instance's field, an error's `message` included, and not `undefined`. A
// catch binding annotated `any` reads the same way.
class Point {
  x = 1;
  y = 2;
}
const p: any = new Point();
console.log(p.x, p.y, p.z);
function message(e: any): string {
  return e.message;
}
console.log(message(new Error("first")), message(new TypeError("second")));
try {
  throw new RangeError("third");
} catch (err: any) {
  console.log(err.name, err.message);
}
