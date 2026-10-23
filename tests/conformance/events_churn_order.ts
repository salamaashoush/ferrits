// Adding, prepending, `once`, removing and emitting in a fixed pseudo-random
// order, against node's answers for who is called, in what order, and what
// `listeners`, `rawListeners`, `listenerCount` and `eventNames` say between.
import { EventEmitter } from "node:events";

let seed = 12345;
function next(n: number): number {
  seed = (seed * 1103515245 + 12345) % 2147483648;
  return seed % n;
}

const e = new EventEmitter();
e.setMaxListeners(0);
const log: string[] = [];
const pool: ((tag: number) => void)[] = [];
for (let k = 0; k < 6; k++) pool.push((tag: number) => log.push(`f${k}:${tag}`));
const names = ["a", "b", "c"];

for (let step = 0; step < 400; step++) {
  const name = names[next(names.length)]!;
  const f = pool[next(pool.length)]!;
  switch (next(6)) {
    case 0: e.on(name, f); break;
    case 1: e.prependListener(name, f); break;
    case 2: e.once(name, f); break;
    case 3: e.prependOnceListener(name, f); break;
    case 4: e.off(name, f); break;
    default: e.emit(name, step); break;
  }
  if (step % 25 === 0) {
    const shown = names.map((n) => {
      const raw = e.rawListeners(n).map((r) => (pool.indexOf(r as (tag: number) => void) >= 0 ? "p" : "w"));
      const own = e.listeners(n).map((l) => pool.indexOf(l as (tag: number) => void));
      return `${n}=${e.listenerCount(n)}[${own.join(",")}](${raw.join("")})`;
    });
    log.push(`${step} ${shown.join(" ")} ${e.eventNames().join("")}`);
  }
}
console.log(log.length);
for (const line of log.slice(-60)) console.log(line);
