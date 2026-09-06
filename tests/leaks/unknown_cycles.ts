// The box is a distinct owned allocation. An external reference to that
// same box must keep its contained object alive throughout collection.
const turns = Number(process.argv[2] ?? "1000");
class Box {
  next: unknown = null;
  value: number;
  constructor(value: number) { this.value = value; }
}
function make(value: number): unknown {
  const box = new Box(value);
  box.next = box;
  return box.next;
}
const held = make(7);
let total = 0;
for (let i = 0; i < turns; i++) {
  const box = make(i);
  total += (box as Box).value;
}
console.log(total, (held as Box).value);
