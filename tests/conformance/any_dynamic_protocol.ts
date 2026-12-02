// Conformance test for Phase 3: closed-world `any` dynamic protocol.
// Covers dynamic reads/writes, compound/update ops, arithmetic/bitwise ops,
// dynamic method calls (`any.m(...)` and `any[k](...)`), and Node TypeErrors.

class Box {
  value: number;
  private _tag = "init";
  constructor(v: number) {
    this.value = v;
  }
  get tag(): string {
    return this._tag;
  }
  set tag(s: string) {
    this._tag = "set:" + s;
  }
  add(x: number, y = 1): number {
    this.value += x + y;
    return this.value;
  }
}

class OpenBox {
  [key: string]: any;
  base: number;
  constructor(b: number) {
    this.base = b;
  }
  scale(k: number): number {
    return this.base * k;
  }
}

function asAny(x: any): any {
  return x;
}

// 1. Dynamic property writes & reads on Dict, Array, TypedArray, Shape, Class, OpenClass
const dict: any = {};
dict.a = 10;
dict["b"] = "hello";
dict.a += 5;
dict.a++;
const k1: any = "c";
dict[k1] = 20;
dict[k1] += 3;
console.log("dict:", dict.a, dict.b, dict.c);

const rec: Record<string, number> = { "0": 100, "foo": 200 };
const kNum: any = 0;
const kStr: any = "foo";
console.log("rec:", rec[kNum], rec[kStr]);

const nums = [1, 2, 3];
const arrAny: any = asAny(nums);
arrAny[1] = 20;
arrAny[3] = 40;
arrAny.push(50);
console.log("arr:", arrAny.length, arrAny[0], arrAny[1], arrAny[3], arrAny[4]);
arrAny.length = 2;
console.log("arr trunc:", arrAny.length, nums.length);

const f32 = new Float32Array(4);
const f32Any: any = asAny(f32);
f32Any[0] = 1.5;
f32Any[2] = 4.25;
f32Any[10] = 99; // out of bounds: silent no-op
console.log("f32:", f32Any.length, f32Any[0], f32Any[1], f32Any[2]);

const shapeObj = { x: 1, y: 2 };
const shapeAny: any = asAny(shapeObj);
shapeAny.x = 7;
shapeAny["y"] += 8;
console.log("shape:", shapeAny.x, shapeAny.y, shapeObj.x, shapeObj.y);

const box = new Box(5);
const boxAny: any = asAny(box);
boxAny.value = 12;
boxAny.tag = "ok";
console.log("box:", boxAny.value, boxAny.tag, boxAny.add(3, 4), boxAny.add(1));

const obox = new OpenBox(4);
const oboxAny: any = asAny(obox);
oboxAny.extra = "dyn";
oboxAny["count"] = 9;
oboxAny.count++;
console.log("obox:", oboxAny.base, oboxAny.extra, oboxAny.count, oboxAny.scale(5));

// 2. Dynamic method calls on Str, Dict callbacks, OpenClass expando callbacks, and computed calls
const strAny: any = asAny("abcdef");
console.log("str:", strAny.slice(1, 4), strAny.toUpperCase());

const fnDict: any = {
  mul: (a: number, b: number) => a * b,
  slice: (s: string) => s + "!",
};
console.log("fnDict:", fnDict.mul(6, 7), fnDict.slice("hi"));

oboxAny.cb = (n: number) => n + 100;
console.log("obox cb:", oboxAny.cb(23));

const mAdd: any = "add";
const mMul: any = "mul";
const mCb: any = "cb";
console.log("computed:", boxAny[mAdd](2, 3), fnDict[mMul](3, 9), oboxAny[mCb](7));

// 3. Dynamic arithmetic, bitwise, compound, and update operators on `any`
let a: any = 15;
let b: any = 4;
console.log("arith:", a - b, a * b, a / b, a % b, b ** 2, 20 - b, a * 3);
console.log("bit:", a & b, a | b, a ^ b, b << 2, a >> 1, (-1 as any) >>> 28);
a -= 5;
a *= 2;
a |= 1;
const pre = ++a;
const post = a--;
console.log("mut:", pre, post, a);

// 4. Null/undefined error behavior
const nil: any = null;
try {
  nil.x = 1;
} catch (e: any) {
  console.log("null write:", e instanceof TypeError);
}
try {
  nil.foo();
} catch (e: any) {
  console.log("null call:", e instanceof TypeError);
}
const notFn: any = { x: 42 };
try {
  notFn.x();
} catch (e: any) {
  console.log("not fn:", e instanceof TypeError);
}
