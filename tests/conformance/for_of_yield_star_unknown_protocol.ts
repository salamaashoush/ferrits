// 1. for...of over any / unknown
function sumAny(src: any): string {
  const out: string[] = [];
  for (const item of src) {
    out.push(String(item));
  }
  return out.join(",");
}

console.log("for-of any arr:", sumAny([1, 2, 3]));
console.log("for-of any str:", sumAny("abc"));
console.log("for-of any set:", sumAny(new Set([10, 20])));
console.log("for-of any map:", sumAny(new Map([["k", 1], ["m", 2]])));

// 2. for...of over structural object with [Symbol.iterator]
const rangeObj = {
  [Symbol.iterator]() {
    let i = 1;
    return {
      next() {
        if (i <= 3) {
          return { value: i++ * 1.5, done: false };
        }
        return { value: 0, done: true };
      },
    };
  },
};

const vals: number[] = [];
for (const x of rangeObj) {
  vals.push(x);
}
console.log("for-of proto shape:", vals.join(","));

// 3. for...of over structural object returning generator
const genObj = {
  *[Symbol.iterator]() {
    yield "x";
    yield "y";
  },
};
const gs: string[] = [];
for (const s of genObj) gs.push(s);
console.log("for-of gen shape:", gs.join("-"));

// 4. yield* over any / unknown
function* delegateAny(src: any): Generator<any> {
  yield "start";
  yield* src;
  yield "end";
}

console.log("yield* any arr:", Array.from(delegateAny([10, 20])).join(","));
console.log("yield* any str:", Array.from(delegateAny("hi")).join(","));
console.log("yield* any set:", Array.from(delegateAny(new Set([7, 8]))).join(","));

// 5. Class with index signature declaration
class Bag {
  name: string;
  [key: string]: any;
  constructor(name: string) {
    this.name = name;
  }
}
const b = new Bag("ok");
console.log("class index sig:", b.name);
