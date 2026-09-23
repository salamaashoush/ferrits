// `new ErrorEvent(type, init)` with node's defaults where the init leaves one
// out, an `error` of any type, and every event surface an `Event` to
// `instanceof`.
const plain = new ErrorEvent("x");
console.log(JSON.stringify(plain.message), JSON.stringify(plain.filename), plain.lineno, plain.colno, plain.error, plain.type);

const full = new ErrorEvent("y", {
  message: "m",
  filename: "f.js",
  lineno: 3,
  colno: 4,
  error: new Error("z"),
  cancelable: true,
});
const thrown = full.error;
console.log(full.message, full.filename, full.lineno, full.colno, thrown instanceof Error ? thrown.message : "?",
  full.cancelable, full.isTrusted);
console.log(new ErrorEvent("n", { error: null }).error, new ErrorEvent("s", { error: "text" }).error);
console.log(full instanceof Event, full instanceof ErrorEvent, new CustomEvent("c") instanceof Event);

class Point {
  x: number;
  constructor(x: number) {
    this.x = x;
  }
}
const detail = new CustomEvent("p", { detail: new Point(3) }).detail;
console.log(detail instanceof Point ? detail.x : "?");

const target = new EventTarget();
target.addEventListener("boom", (e) => {
  console.log("heard", e.type, e instanceof ErrorEvent ? e.message : "?");
});
target.dispatchEvent(new ErrorEvent("boom", { message: "hello" }));
