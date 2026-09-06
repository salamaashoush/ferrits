function makeBase(tag: string) {
  let count = 0;
  return class {
    value: number;
    constructor(value: number) { this.value = value; }
    read(): string { return tag + ":" + this.value + ":" + ++count; }
  };
}
function makeChild(tag: string) {
  class Child extends makeBase(tag) {
    child(): string { return tag + " child"; }
  }
  return Child;
}
const A = makeChild("a");
const B = makeChild("b");
console.log(new A(1).read(), new A(2).read(), new B(3).read(), new A(4).child());

let evaluations = 0;
function countedBase(tag: string) {
  evaluations++;
  return makeChild(tag);
}
function makeGrandchild(tag: string) {
  const Parent = countedBase(tag);
  return class extends Parent {
    grandchild(): string { return tag + " grandchild"; }
  };
}
const G = makeGrandchild("g");
const H = makeGrandchild("h");
console.log(evaluations, G === H);
console.log(new G(5).read(), new G(6).read(), new H(7).read());
console.log(new G(8).child(), new H(9).grandchild(), evaluations);
