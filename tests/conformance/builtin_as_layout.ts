// A value the runtime lays out, where an object type naming some of its
// members is wanted: a string or an array as a `{ length: number }`, a `Map`
// or a `Set` as a `{ size: number }`.
interface Sized {
  size: number;
}

function count(x: { length: number }): number {
  return x.length;
}

function sized(x: Sized): number {
  return x.size;
}

const text: string = "abc";
const list: number[] = [1, 2];
console.log(count(text), count(list), count("literal"), count([text, text, text]));

const map = new Map<string, number>([["a", 1]]);
const set = new Set<number>([1, 2, 3]);
console.log(sized(map), sized(set));
map.set("b", 2);
const held: Sized = map;
console.log(held.size);
