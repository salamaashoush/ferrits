const events: string[] = [];

class Box {
  count: number = 7;
  label: string = "box";
  get double(): number {
    events.push("double");
    return this.count * 2;
  }
}
type OpenBox = Box & Record<string, unknown>;
type Key = "count" | "label" | "double";

function read(value: OpenBox, key: Key): number | string {
  return value[key];
}

const box = new Box() as OpenBox;
for (const key of ["count", "label", "double"] as Key[]) {
  console.log(read(box, key));
}
console.log(events.join(","));

function receiver(): OpenBox {
  events.push("receiver");
  return box;
}
function key(): Key {
  events.push("key");
  box.count = 9;
  return "double";
}
console.log(receiver()[key()]);
console.log(events.join(","));

function shapeRead(value: { count: number; label: string }, key: "count" | "label"): number | string {
  return value[key];
}
console.log(shapeRead({ count: 1.5, label: "shape" }, "count"));
console.log(shapeRead({ count: 1.5, label: "shape" }, "label"));

function optional(value: { name?: string; count: number }, key: "name" | "count"): string | number | undefined {
  return value[key];
}
console.log(optional({ count: 42 }, "name"), optional({ count: 42 }, "count"));

function same(value: { first: number; second: number }, key: "first" | "second"): number {
  return value[key];
}
console.log(same({ first: 1.25, second: 2.5 }, "first"), same({ first: 1.25, second: 2.5 }, "second"));

function get<T, K extends keyof T>(value: T, key: K): T[K] {
  return value[key];
}
for (const selected of ["count", "label"] as ("count" | "label")[]) {
  console.log(get(box, selected));
  console.log(get({ count: 2.5, label: "generic" }, selected));
}

interface Summary {
  readonly count: number;
  readonly label: string;
}
function viewRead(value: Summary, key: "count" | "label"): number | string {
  return value[key];
}
console.log(viewRead(box, "count"), viewRead(box, "label"));
