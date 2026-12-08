// `this` inside `function(this: unknown)` forwarded through `apply` / `call`
// to `Function` and typed functions, and `function(this: any)` adapted into a
// receiverless callback slot and called repeatedly.

function add(a: number, b: number): number {
  return a + b;
}

function double(n: number): number {
  return n * 2;
}

function formatNum(n: number): string {
  return `n=${n}`;
}

// 1. `flow`-like composition with `Function` parameters (`this_param: Some(Ty::Any)`).
function flow2(ab: Function, bc?: Function): (...args: any[]) => any {
  return function (this: unknown) {
    return bc!(ab.apply(this, arguments));
  };
}

function flow3(ab: Function, bc: Function, cd: Function): (...args: any[]) => any {
  return function (this: unknown) {
    return cd(bc(ab.apply((this), arguments)));
  };
}

const addThenDouble = flow2(add, double);
console.log("flow2:", addThenDouble(3, 4));
const addDoubleFmt = flow3(add, double, formatNum);
console.log("flow3:", addDoubleFmt(5, 6));

// 2. `flow`-like composition with typed functions.
function flowTyped(
  ab: (a: number, b: number) => number,
  bc: (n: number) => string,
): (a: number, b: number) => string {
  return function (this: unknown) {
    return bc(ab.apply(this, arguments as any));
  };
}

const typedFlow = flowTyped(add, formatNum);
console.log("flowTyped:", typedFlow(10, 20));

// 3. `dual`-like `function(this: any)` adapted to a `this_param: None` callback
//    and invoked repeatedly to exercise RC ownership of the missing `this`.
type BinaryNum = (a: number, b: number) => number;

function makeDual(fn: Function): BinaryNum {
  return function (this: any): number {
    return fn.apply(this, arguments);
  };
}

const dualAdd: BinaryNum = makeDual(add);
console.log("dualAdd:", dualAdd(7, 8));

let dualAcc = 0;
for (let i = 0; i < 200; i++) {
  dualAcc = dualAcc + dualAdd(i, 1);
}
console.log("dualAcc:", dualAcc);

// Direct assignment of `function(this: any)` to a `this_param: None` slot.
const anyThisFn: (this: any, a: number, b: number) => number = function (
  this: any,
  a: number,
  b: number,
): number {
  return add.call(this, a, b);
};
const plainCb: BinaryNum = anyThisFn;
let cbAcc = 0;
for (let i = 0; i < 200; i++) {
  cbAcc = cbAcc + plainCb(i, 2);
}
console.log("cbAcc:", cbAcc);

// 4. `fn.call(this, ...)` inside `function(this: unknown)` for `Function` and
//    typed functions.
function wrapCallFn(fn: Function): (a: number, b: number) => any {
  return function (this: unknown, a: number, b: number) {
    return fn.call(this, a, b);
  };
}

function wrapCallTyped(
  fn: (a: number, b: number) => number,
): (a: number, b: number) => number {
  return function (this: unknown, a: number, b: number): number {
    return fn.call(this, a, b);
  };
}

console.log("wrapCallFn:", wrapCallFn(add)(9, 10));
console.log("wrapCallTyped:", wrapCallTyped(add)(11, 12));
console.log("wrapCallAnyThis:", wrapCallFn(anyThisFn)(13, 14));
