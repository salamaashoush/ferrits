class Item {
  value: number;
  constructor(value: number) { this.value = value; }
}
interface Factory<T> { new(value: number): T; }
interface ItemFactory { new(value: number): Item; }
type LiteralFactory = { new(value: number): Item; };
const generic: Factory<Item> = Item;
const plain: ItemFactory = Item;
const literal: LiteralFactory = Item;
console.log(new generic(1).value, new plain(2).value, new literal(3).value);
console.log(generic === plain, literal === Item);
function make(factory: Factory<Item>): Item { return new factory(4); }
console.log(make(generic).value);
