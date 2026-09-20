class Item {
  value: number;
  constructor(value: number) { this.value = value; }
}

function sumPairs(items: Item[], count: number): number {
  let result = 0;
  for (let i = 0; i < count; i++) {
    const a = items[i & 3]!;
    const b = items[(i + 1) & 3]!;
    const alias = a;
    result += (i & 1) === 0 ? alias.value * b.value : alias.value + b.value;
  }
  return result;
}

const turns = Number(process.argv[2] ?? "1000");
let checksum = 0;
for (let i = 0; i < turns; i++) {
  const items = [new Item(i), new Item(i + 1), new Item(i + 2), new Item(i + 3)];
  checksum += sumPairs(items, 16);
}
console.log(checksum);
