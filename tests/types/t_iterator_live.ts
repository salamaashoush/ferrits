const values = [1, 2];
const iter = values.values();
for (const value of iter) {
  console.log(value);
  if (value === 1) values.push(3);
}
const remaining = [4, 5].values();
for (const value of remaining) {
  console.log("first", value);
  break;
}
console.log("next", remaining.next().value);
console.log(iter.next().done);
values.push(6);
console.log(iter.next().done);

const shared = ["a", "b"].values();
function* relay(): Generator<string> { yield* shared; }
const delegated = relay();
console.log("delegated", delegated.next().value);
console.log("shared", shared.next().value);
console.log("done", delegated.next().done);

const strings = ["heap" + values.length, "later" + values.length];
for (const value of strings.values()) {
  strings.shift();
  console.log("kept", value);
}

async function asyncIteration() {
  const values = [10, 20];
  for await (const value of values.values()) {
    console.log("await", value);
    if (value === 10) values.push(30);
  }
}
asyncIteration();
