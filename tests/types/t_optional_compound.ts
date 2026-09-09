function update(box: { value?: number }): void {
 console.log(box.value! += 2, box.value);
 console.log(box.value! *= 3, box.value);
 console.log(box.value! **= 2, box.value);
}
update({value: 1}); update({});
class Item { value?: number = 2; extra = 'owned'; }
const item = new Item();
update(item);
console.log(item.value);
const bits: { value?: number } = {};
console.log(bits.value! |= 2, bits.value! <<= 3, bits.value! >>>= 1);
let effects = '';
const left = { value: 1 };
const other = { value: 100 };
let current = left;
function rhs(): number { effects += 'r'; current.value = 50; current = other; return 2; }
console.log(current.value += rhs(), left.value, other.value, effects);
const text: { value?: string } = {};
console.log(text.value! += 'x', text.value);
const numbers: (number | undefined)[] = [undefined];
console.log(numbers[0]! += 2, numbers[0]);

export {};
