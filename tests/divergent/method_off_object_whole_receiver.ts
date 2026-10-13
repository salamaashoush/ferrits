// irreconcilable: a `string` that is `undefined` has no representation.
// A method called off its object reads `this` as `undefined`, and one that
// hands the whole of it to `JSON.stringify` gets `undefined` back in node,
// from a function its own signature says answers a string. Here the read
// through the receiver that is not there throws, as every other one does.
export {};
const o = {
  n: 1,
  json(): string {
    return JSON.stringify(this);
  },
};
console.log(o.json());
const { json } = o;
try {
  console.log(json());
} catch (e) {
  console.log("threw", e instanceof TypeError);
}
