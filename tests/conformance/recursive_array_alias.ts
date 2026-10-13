// An array alias that names itself in what it holds. `tsc` makes such an
// array a reference whose element type is read when it is first asked for, so
// an element of a `Nest` is `number | Nest` and a test on one narrows it to
// the number or to the array. Read eagerly the alias would still be resolving
// when its own name is met, and every element would be `any`.

type Nest = (number | Nest)[];

// An array and a record that each hold the other as well as themselves.
type List = (number | Dict | List)[];
type Dict = { [key: string]: number | List | Dict };

function sum(nest: Nest): number {
  let total = 0;
  for (const item of nest) {
    if (typeof item === "number") total += item;
    else total += sum(item);
  }
  return total;
}

function depth(nest: Nest): number {
  let deepest = 0;
  for (const item of nest) {
    if (Array.isArray(item)) deepest = Math.max(deepest, depth(item));
  }
  return deepest + 1;
}

function flatten(nest: Nest, out: number[]): number[] {
  for (let i = 0; i < nest.length; i++) {
    const item = nest[i];
    if (item === undefined) continue;
    if (typeof item === "number") out.push(item);
    else flatten(item, out);
  }
  return out;
}

// A callback's parameter is typed from the element the alias names.
function count(nest: Nest): number {
  return nest.reduce((n: number, item) => n + (typeof item === "number" ? 1 : count(item)), 0);
}

function weigh(value: List | Dict): number {
  let total = 0;
  if (Array.isArray(value)) {
    for (const item of value) {
      if (typeof item === "number") total += item;
      else total += weigh(item);
    }
  } else {
    for (const key of Object.keys(value)) {
      const item = value[key];
      if (item === undefined) continue;
      total += typeof item === "number" ? item : weigh(item);
    }
  }
  return total;
}

// A nested literal, written where the alias is what says it fits.
console.log(sum([1, [2, [3, 4]], 5]));

const tree: Nest = [1, [2, [3, 4]], 5, [[6]]];
console.log(sum(tree), depth(tree), count(tree), flatten(tree, []).join(","));

const empty: Nest = [];
console.log(sum(empty), depth(empty), count(empty));

// An element narrowed to the alias is the array it names, so a push through
// it is seen from the root.
const inner = tree[1];
if (inner !== undefined && typeof inner !== "number") {
  inner.push(10, [20]);
  console.log(sum(tree), depth(tree), inner.length);
}

const list: List = [1, { a: 2, b: [3, { c: 4 }] }, [5, [6]]];
const dict: Dict = { x: [1, 2], y: { z: 3, w: [4, { v: 5 }] } };
console.log(weigh(list), weigh(dict));
