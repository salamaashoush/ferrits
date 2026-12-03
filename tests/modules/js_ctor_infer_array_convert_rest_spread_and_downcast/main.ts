import {
  Item,
  LeafA,
  LeafB,
  makeFromCtor,
  inferFromCallback,
  convertArrays,
  downcastHelper,
  compoundOptMul,
  unionRecordRead,
  restAndSpreadUnknown,
  cjsDefaultInterop,
} from "./lib.mjs";

const item = makeFromCtor(Item);
console.log("ctor", item.label);

let seen = "";
const echoed = inferFromCallback({ onItem: (it: Item) => { seen = it.label; } }, item);
console.log("cb", seen, echoed.label);

const recs: Record<string, any>[] = [{ x: 10 }, { x: 25 }];
console.log("arr", convertArrays(recs));

console.log("down", downcastHelper(new LeafA(7)), downcastHelper(new LeafB("hi")));
console.log("mul", compoundOptMul([6], 3));
console.log("rec", unionRecordRead({ a: 1, "2": 20 }, "a"), unionRecordRead({ a: 1, "2": 20 }, 2));
console.log("rest-spread", restAndSpreadUnknown({ skip: "yes", k1: 1, k2: 2 }, [2, 3]));
console.log("interop", cjsDefaultInterop((n: number) => n * 2));
