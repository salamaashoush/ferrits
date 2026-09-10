function brands(value: unknown): void {
  console.log(value instanceof Map, value instanceof Set);
}
brands(new Map<string, number>([["value", 1.25]]));
brands(new Set<number>([2.5]));
brands({ value: 1 });
brands(null);
brands(undefined);
brands("value");
const numbers = new Map<number, number>([[1, 2.5]]);
const words = new Set<string>(["value"]);
console.log(numbers instanceof Map, numbers instanceof Set);
console.log(words instanceof Set, words instanceof Map);
function size(value: Map<string, number> | Set<string>): number {
  return value instanceof Map ? value.get("value") ?? 0 : value.size;
}
console.log(size(new Map<string, number>([["value", 1.25]])), size(words));

function inspect(value: unknown): void {
  if (value instanceof Map) {
    console.log(value.size, value.get("value"), value.has("value"), value.get(5), value.has(null));
    console.log(value.delete("missing"), value.delete("value"), value.size);
  }
  if (value instanceof Set) {
    console.log(value.size, value.has(2.5), value.has("2.5"));
    console.log(value.delete(2.5), value.size);
  }
}
const map = new Map<string, number>([["value", 1.25]]);
const set = new Set<number>([2.5]);
inspect(map);
inspect(set);
console.log(map.size, set.size);

const boxedMap = new Map<any, number | undefined>();
const objectKey = { value: 1 };
boxedMap.set(1, 1.25);
boxedMap.set("value", 2.5);
boxedMap.set(objectKey, 3.75);
boxedMap.set(undefined, undefined);
console.log(boxedMap.get(1), boxedMap.get("value"), boxedMap.get(objectKey));
console.log(boxedMap.has(undefined), boxedMap.get(undefined), boxedMap.has(null), boxedMap.get(null));
console.log(boxedMap.delete(objectKey), boxedMap.delete(objectKey), boxedMap.size);

const boxedSet = new Set<any>([1.25, "value", objectKey, undefined]);
console.log(boxedSet.has(1.25), boxedSet.has("value"), boxedSet.has(objectKey), boxedSet.has(null));
console.log(boxedSet.delete(undefined), boxedSet.delete(undefined), boxedSet.size);

boxedMap.set(NaN, 7.5);
boxedMap.set(-0, 8.5);
console.log(boxedMap.get(NaN), boxedMap.get(0), boxedMap.get(-0), boxedMap.get(99));
