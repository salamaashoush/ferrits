// These cycles need no compiler-owned class or closure layout. Runtime
// containers must offer roots and decode their tagged unknown children.
const turns = Number(process.argv[2] ?? "1000");
function arrayCycle(): unknown[] {
  const values: unknown[] = [];
  values.push(values);
  return values;
}
const held = arrayCycle();
let total = 0;
for (let i = 0; i < turns; i++) {
  const values = arrayCycle();
  const record: Record<string, unknown> = {};
  record.self = record;
  const map = new Map<string, unknown>();
  map.set("self", map);
  total += values.length + map.size;
  // A cleared cycle can reach zero while its allocation remains buffered.
  if (i % 2 === 0) {
    values.pop();
    map.clear();
    record.self = null;
  }
}
console.log(total, held.length);
