import { Widget, MiniPool, BaseRunner, DoubleRunner } from "./lib.mjs";

const pool = new MiniPool();
const w = pool.get(Widget, { label: "ok", value: 42 });
console.log("widget:" + w.label + ":" + w.value + ":" + pool.count());

function invoke(r: BaseRunner, n: number): number {
    return r.run(n);
}

const dr = new DoubleRunner();
console.log("run:" + invoke(dr, 7) + ":" + invoke(dr, 11));
console.log("hist:" + dr.history().join(","));
