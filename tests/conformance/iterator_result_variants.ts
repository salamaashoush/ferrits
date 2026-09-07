function describe(step: IteratorResult<number, string>): string {
  if (step.done) return step.value.toUpperCase();
  return String(step.value + 1);
}
console.log(describe({ value: 41 }));
console.log(describe({ done: false, value: 9 }));
console.log(describe({ done: true, value: "end" }));
function reversed(step: { done: true; value: string } | { done?: false; value: number }): string {
  if (!step.done) return String(step.value + 1);
  return step.value.toUpperCase();
}
console.log(reversed({ done: true, value: "reverse" }));
console.log(reversed({ done: false, value: 2 }));
console.log(reversed({ value: 5 }));
const absent: IteratorYieldResult<number> = { value: 3 };
const yielded: IteratorYieldResult<number> = { done: false, value: 4 };
const returned: IteratorReturnResult<string> = { done: true, value: "return" };
console.log(absent.done, yielded.done, returned.done);
console.log(describe(absent), describe(yielded), describe(returned));
let total = 0;
for (let i = 0; i < 1000; i++) {
  total += describe({ done: true, value: "item" + String(i) }).length;
}
console.log(total);

function explicit(step: IteratorResult<number, string>): string {
  if (step.done === true) return step.value.toUpperCase();
  return String(step.value + 2);
}
console.log(explicit({ value: 3 }), explicit({ done: true, value: "explicit" }));
function falseBranch(step: IteratorResult<number, string>): string {
  if (false === step.done) return String(step.value + 3);
  return String(step.value);
}
console.log(falseBranch({ done: false, value: 4 }), falseBranch({ value: 8 }));

function unequal(step: IteratorResult<number,string>): string {
 if (step.done !== true) return String(step.value + 1);
 return step.value.toUpperCase();
}
function preserve(step: IteratorResult<number,string>): string {
 if (step.done !== false) return String(step.value);
 return String(step.value + 2);
}
console.log(unequal({value:4}), unequal({done:true,value:"end"}));
console.log(preserve({value:5}),preserve({done:false,value:6}),preserve({done:true,value:"ok"}));

interface Stepper { next(): IteratorResult<number, string>; }
class Counter {
  index: number = 0;
  next(): IteratorResult<number, string> {
    if (this.index >= 3) return { done: true, value: "finished" };
    this.index += 1;
    return { value: this.index };
  }
}
function collect(iterator: Stepper): number {
  let total = 0;
  while (true) {
    const step = iterator.next();
    if (step.done) { console.log(step.value.toUpperCase()); break; }
    total += step.value;
  }
  return total;
}
console.log(collect(new Counter()));
