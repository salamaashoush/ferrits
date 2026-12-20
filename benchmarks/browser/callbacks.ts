import { Event, EventTarget } from "ferrits:dom";

const count = Number(process.argv[2] ?? "1000000");
const target = new EventTarget();
const event = new Event("tick");
let calls = 0;
const callback = () => { calls++; };
const listener = target.addEventListener("tick", callback);

for (let i = 0; i < 10000; i++) target.dispatchEvent(event);
calls = 0;
const start = performance.now();
for (let i = 0; i < count; i++) target.dispatchEvent(event);
const dispatch = performance.now() - start;
target.removeEventListener("tick", listener);
if (calls !== count) throw new Error("callback count differs");

const churnStart = performance.now();
for (let i = 0; i < count; i++) {
  const id = target.addEventListener("tick", callback);
  target.removeEventListener("tick", id);
}
const churn = performance.now() - churnStart;

console.log(`dispatch: ${count} calls in ${dispatch.toFixed(2)} ms`);
console.log(`registrations: ${count} pairs in ${churn.toFixed(2)} ms`);
console.log("callbacks: ok");
