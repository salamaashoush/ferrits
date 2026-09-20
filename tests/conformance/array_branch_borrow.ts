import { strictEqual } from "node:assert";

class Sample {
  value: number;
  constructor(value: number) { this.value = value; }
}

function readBranches(values: Sample[], count: number): number {
  let sum = 0;
  for (let i = 0; i < count; i++) {
    const a = values[i & 3]!;
    const b = values[(i + 1) & 3]!;
    const alias = a;
    if ((i & 1) === 0) sum += alias.value * b.value;
    else sum += alias.value + b.value;
  }
  return sum;
}

function replaceElement(values: Sample[]): number {
  const kept = values[0]!;
  const alias = values;
  alias[0] = new Sample(99);
  return kept.value;
}

function mutateByCall(values: Sample[], mutate: () => void): number {
  const kept = values[0]!;
  mutate();
  return kept.value;
}

function reassignContainer(values: Sample[]): number {
  const kept = values[0]!;
  values = [new Sample(91)];
  return kept.value + values[0]!.value;
}

function escaped(values: Sample[]): Sample { return values[0]!; }

function mixedSource(values: Sample[], make: () => Sample, useMade: boolean): number {
  const made = make();
  let kept = values[0]!;
  if (useMade) kept = made;
  return kept.value;
}

function mixedParameter(values: Sample[], other: Sample, useOther: boolean): number {
  let kept = values[0]!;
  if (useOther) kept = other;
  return kept.value;
}

function afterThrow(values: Sample[]): number {
  const kept = values[0]!;
  try {
    values.pop();
    throw new Error("saladin borrow lifetime");
  } catch {
    return kept.value;
  }
}

const samples = [new Sample(2), new Sample(3), new Sample(5), new Sample(7)];
for (const count of [0, 1, 2, 9, 1000]) {
  let expected = 0;
  for (let i = 0; i < count; i++) {
    const a = [2, 3, 5, 7][i & 3]!;
    const b = [2, 3, 5, 7][(i + 1) & 3]!;
    expected += (i & 1) === 0 ? a * b : a + b;
  }
  strictEqual(readBranches(samples, count), expected);
}
strictEqual(replaceElement([new Sample(13)]), 13);
const mutable = [new Sample(17)];
strictEqual(mutateByCall(mutable, () => { mutable.pop(); }), 17);
strictEqual(reassignContainer([new Sample(19)]), 110);
const temporary = [new Sample(23)];
const kept = escaped(temporary);
temporary.pop();
strictEqual(kept.value, 23);
strictEqual(afterThrow([new Sample(29)]), 29);
strictEqual(mixedSource(samples, () => new Sample(31), true), 31);
strictEqual(mixedSource(samples, () => new Sample(31), false), 2);
strictEqual(mixedParameter(samples, new Sample(37), true), 37);
strictEqual(mixedParameter(samples, new Sample(37), false), 2);
console.log("array branch borrow");
