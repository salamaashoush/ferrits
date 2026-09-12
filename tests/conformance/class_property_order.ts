import { strictEqual } from "node:assert";

class Base {
  z = 1;
  "10" = 10;
  "2" = 2;
  #secret = 3;
  get accessor(): number { throw new Error("prototype getter must not run"); }
  secret(): number { return this.#secret; }
}
class Child extends Base {
  tail = 9;
  optional?: number;
}
function keys(value: Base): string { return Object.keys(value).join(","); }
strictEqual(keys(new Base()), "2,10,z");
strictEqual(keys(new Child()), "2,10,z,tail,optional");

class Optional {
  value?: number;
  declare absent?: number;
}
const optional = new Optional();
strictEqual(Object.keys(optional).join(","), "value");
optional.absent = undefined;
strictEqual(Object.keys(optional).join(","), "value,absent");
delete optional.value;
strictEqual(Object.keys(optional).join(","), "absent");
console.log("class property order passed");

class WideBase {
  field00 = 0;
  field01 = 1;
  field02 = 2;
  field03 = 3;
  field04 = 4;
  field05 = 5;
  field06 = 6;
  field07 = 7;
  field08 = 8;
  field09 = 9;
  field10 = 10;
  field11 = 11;
  field12 = 12;
  field13 = 13;
  field14 = 14;
  field15 = 15;
  field16 = 16;
  field17 = 17;
  field18 = 18;
  field19 = 19;
  field20 = 20;
  field21 = 21;
  field22 = 22;
  field23 = 23;
  field24 = 24;
  field25 = 25;
  field26 = 26;
  field27 = 27;
  field28 = 28;
  field29 = 29;
  field30 = 30;
  field31 = 31;
  optional?: number;
}
class WideChild extends WideBase {
  declare extra?: number;
}
function clearBase(value: WideBase): void {
  delete value.optional;
}
function makeWide(): WideChild {
  return new WideChild();
}
const wide = makeWide();
strictEqual(Object.keys(wide).length, 33);
strictEqual(Object.keys(wide).includes("extra"), false);
wide.extra = undefined;
strictEqual(Object.keys(wide).length, 34);
clearBase(wide);
strictEqual(Object.keys(wide).length, 33);
strictEqual(Object.keys(wide).includes("optional"), false);
strictEqual(Object.keys(wide).includes("extra"), true);
console.log("class field presence across inheritance passed");
