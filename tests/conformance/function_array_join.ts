// An array literal of functions is typed element by element, as `tsc` types
// it with nothing around it, so one answering a value and one answering
// nothing are one list of functions a caller reads nothing back from.
class Box {
  v = 3;
}
const kept: Box[] = [];
const steps = [
  () => { const b = new Box(); kept.push(b); return b; },
  () => { kept.pop(); },
  () => new Box(),
];
for (const step of steps) step();
console.log(kept.length, steps.length);
