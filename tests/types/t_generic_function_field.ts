class Gate {
  label = "gate";
  apply = <T>(value: T): T => { console.log(this.label); return value; };
  defaulted = <T>(value: T, count: number = 10): T => { console.log(count); return value; };
  wrap = <T>(value: T): { value: T } => ({ value });
  length = <T extends string>(value: T): number => value.length;
}
const gate = new Gate();
console.log(gate.apply(42), gate.apply("hello"), gate.apply(false));
const detached = gate.apply;
console.log(detached("detached"));
console.log(gate.wrap(42).value, gate.wrap("boxed").value, gate.length("four"));
class Child extends Gate {}
const child = new Child();
child.label = "child";
console.log(child.apply<number>(7));
console.log(gate.defaulted("default"), gate.defaulted("explicit", 3));
