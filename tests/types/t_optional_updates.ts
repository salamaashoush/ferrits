function updates(box: { value?: number }): void {
  console.log(box.value!++, box.value, ++box.value!, box.value);
  console.log(box.value!--, box.value, --box.value!, box.value);
}
updates({ value: 1 });
updates({});
const nullable: { value: number | null } = { value: null };
console.log(nullable.value!++, nullable.value, ++nullable.value!, nullable.value);
let local: number | undefined = 3;
const read = () => local;
console.log(local!++, read(), ++local!, read());
const numbers: (number | undefined)[] = [1, undefined];
console.log(numbers[0]!++, ++numbers[0]!, numbers[0]);
console.log(numbers[1]!++, ++numbers[1]!, numbers[1]);
interface Counter { value?: number }
class Item { value?: number = 8; extra = 'item'; }
const item = new Item();
const view: Counter = item;
updates(view);
console.log(item.value);

export {};
