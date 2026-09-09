interface View { value: number; callback: (value: number) => string; other: string }
class Source {
 value = 1;
 callback = (value: number): string => 'value-' + value;
 other = 'unused';
}
const source = new Source();
const view: View = source;
console.log(view.value, source.value);
function change(value: View): string { value.other = 'changed'; return value.callback(value.value); }
console.log(change(view), source.other);
const second: View = { value: 2, callback: n => 'second-' + n, other: 'second' };
console.log(change(second), second.other);
function key() {}
// Declaring unused properties must not build their access operations.
const contract = key as any as { label: string; toString(): string; length: number };
contract.label = 'service';
console.log(contract.label, typeof contract, key === (contract as any));
export {};
