const turns = Number(process.argv[2] ?? "500");
class Item {
  text: string;
  constructor(value: number) {
    this.text = "item-" + value;
    if (value % 2 === 0) throw new Error(this.text);
  }
}
function create(C: new(value: number) => Item, value: number): Item {
  return new C(value);
}
let total = 0;
for (let i = 0; i < turns; i++) {
  const C: new(value: number) => Item = Item;
  try { total += create(C, i).text.length; }
  catch (error) { if (error instanceof Error) total += error.message.length; }
}
console.log(total);
