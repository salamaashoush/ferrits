export {};

interface NamedValue { value: number; name: string }
interface Value { value: number }

const original: Promise<NamedValue> = Promise.resolve({ value: 7, name: "Salama" });
const view: Promise<Value> = original;
console.log((await view).value, (await original).name);
const named = await original;
named.value = 11;
console.log((await view).value, (await original) === named);

const first = Promise.withResolvers<void>();
const second = Promise.withResolvers<void>();
const order: string[] = [];
const pending: Promise<void>[] = [
  first.promise.then(() => { order.push("first"); }),
  second.promise.then(() => { order.push("second"); }),
  Promise.resolve(),
];
const all = Promise.all(pending);
const observed = all.then(values => {
  order.push("all");
  console.log(values.length, values[0] === undefined, values[1] === undefined, values[2] === undefined);
});
second.resolve(undefined);
first.resolve(undefined);
order.push("sync");
await observed;
console.log(order.join(","));

const empty: Promise<void>[] = [];
console.log((await Promise.all(empty)).length);
const ready: Promise<void>[] = [Promise.resolve(), Promise.resolve()];
const readyValues = await Promise.all(ready);
console.log(readyValues.length, readyValues[0] === undefined, readyValues[1] === undefined);

let calls = 0;
function nothing(): void { calls++; }
const direct: void[] = [nothing(), nothing()];
for (let i = 0; i < 20; i++) direct.push(nothing());
let index = 0;
direct[index++] = nothing();
console.log(direct.length, calls, index, direct[index++] === undefined, index);
console.log(direct[30] === undefined);
const produces = () => { calls++; return 42; };
const discarded: () => void = produces;
discarded();
console.log(calls);

const reason = new Error("rejected void input");
const rejected: Promise<void>[] = [Promise.resolve(), Promise.reject(reason)];
try {
  await Promise.all(rejected);
  throw new Error("Promise.all must reject");
} catch (error) {
  console.log(error === reason);
}
