// First-class Object.prototype methods: hasOwnProperty, propertyIsEnumerable, toString.

const has = Object.prototype.hasOwnProperty;
const propEnum = Object.prototype.propertyIsEnumerable;
const toStr = Object.prototype.toString;

class Box {
  x: number;
  constructor(x: number) {
    this.x = x;
  }
}

const plain = { a: 1, b: "two" };
const dict: Record<string, number> = { foo: 10, bar: 20 };
const nullDict: Record<string, number> = Object.create(null);
nullDict["k"] = 7;
const arr = [10, 20, 30];
const box = new Box(42);

console.log(has.call(plain, "a"), has.call(plain, "c"), has.call(plain, "toString"));
console.log(Object.prototype.hasOwnProperty.call(dict, "foo"), Object.prototype.hasOwnProperty.call(dict, "baz"));
console.log(has.call(nullDict, "k"), has.call(nullDict, "z"));
console.log(has.call(arr, "0"), has.call(arr, "3"), has.call(arr, "length"));
console.log(has.call(box, "x"), has.call(box, "y"));

const boundHas = has.bind(plain);
console.log(boundHas("a"), boundHas("missing"));

console.log(propEnum.call(plain, "a"), propEnum.call(plain, "missing"));
console.log(propEnum.call(arr, "0"), propEnum.call(arr, "length"));

console.log(toStr.call(undefined));
console.log(toStr.call(null));
console.log(toStr.call(true));
console.log(toStr.call(123));
console.log(toStr.call("hi"));
console.log(toStr.call(arr));
console.log(toStr.call(plain));
console.log(toStr.call(dict));
console.log(toStr.call(new Float32Array(2)));
console.log(toStr.call(new Map<string, number>()));
console.log(toStr.call(new Set<number>()));
console.log(toStr.call(/abc/));
