type Values<K extends PropertyKey, V> = { [P in K]: V };
type OptionalValues<K extends PropertyKey, V> = { [P in K]?: V };

function read(values: Values<PropertyKey, number>, key: string): number {
  return values[key] ?? 0;
}
function optional(values: OptionalValues<PropertyKey, number>, key: string): number {
  return values[key] ?? 0;
}
console.log(read({ value: 4 }, "value"), read({}, "missing"));
console.log(optional({ value: 5 }, "value"), optional({}, "missing"));

type NumberNames = { [P in 1 | 2]: P };
const numbers: NumberNames = { 1: 1, 2: 2 };
console.log(numbers[1], numbers[2]);

const key = Symbol("sashoush");
type SymbolValues = { [P in typeof key]: string };
const symbols: SymbolValues = { [key]: "value" };
console.log(symbols[key]);

type WithoutTag<T> = { [P in keyof T as P extends "_tag" ? never : P]: T[P] };
const filtered: WithoutTag<{ _tag: string; value: number }> = { value: 6 };
const open: WithoutTag<Record<string, number>> = { value: 7 };
console.log(filtered.value, open["value"]);

type Joined = { [P in "a" | "b" as "value"]: P };
const first: Joined = { value: "a" };
const second: Joined = { value: "b" };
type Expanded = { [P in "value" as "left" | "right"]: number };
const expanded: Expanded = { left: 8, right: 9 };
console.log(first.value, second.value, expanded.left, expanded.right);

type EmptyValues = { [P in never]: number }[never];
const empty: [EmptyValues] extends [never] ? true : false = true;
const numeric: NumberNames[1] = 1;
const allKeys: Values<PropertyKey, number>[PropertyKey] = 10;
console.log(empty, numeric, allKeys);

const source: string[] = ["value", "value", "other"];
const keys = new Set<PropertyKey>(source);
source[0] = "changed";
keys.add(1);
keys.add(key);
console.log(keys.size, keys.has("value"), keys.has("changed"), keys.has(1), keys.has(key));
