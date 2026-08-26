// typeof, void, `in`, the logical assignments, the comma operator, for-in and
// the property order the four enumerating operations have to agree on.

const n = 1;
const s = "text";
const b = true;
const arr = [1, 2, 3];
function fn(x: number): number {
  return x + 1;
}

console.log(typeof n, typeof s, typeof b, typeof arr, typeof fn);
console.log(typeof null, typeof undefined);

let maybe: string | undefined = undefined;
console.log(typeof maybe);
maybe = "here";
console.log(typeof maybe);

let nullable: number | null = null;
console.log(typeof nullable);
nullable = 7;
console.log(typeof nullable);

console.log(void 0, void fn(1));

let filled: number | undefined = undefined;
filled ??= 5;
filled ??= 9;
console.log(filled);

let zero = 0;
zero ||= 7;
zero ||= 8;
console.log(zero);

let one = 1;
one &&= 9;
let none = 0;
none &&= 4;
console.log(one, none);

// The target reference is evaluated once, and the right hand side only on the
// turn that stores.
let reads = 0;
let writes = 0;
function slot(): number {
  reads = reads + 1;
  return 1;
}
function replacement(): number {
  writes = writes + 1;
  return 42;
}
const cells = [0, 0, 0];
cells[slot()] ||= replacement();
cells[slot()] ||= replacement();
console.log(cells[1], reads, writes);

class Point {
  x: number;
  y: number;

  constructor(x: number, y: number) {
    this.x = x;
    this.y = y;
  }
}

const p = new Point(3, 4);
console.log("x" in p, "z" in p);

const record = { zebra: 1, apple: 2, mango: 3 };
console.log("apple" in record, "pear" in record);

let counter = 0;
const commaed = (counter = counter + 1, counter = counter + 10, counter);
console.log(commaed, counter);

console.log(Object.keys(record).join(","));
console.log(Object.values(record).join(","));
for (const pair of Object.entries(record)) {
  console.log(pair[0], pair[1]);
}

for (const key in record) {
  console.log("key", key);
}
for (const key in p) {
  console.log("field", key);
}
for (const index in arr) {
  console.log("index", index);
}
