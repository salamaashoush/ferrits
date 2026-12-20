// The same parallel map as `map.ts`, written with `ferrits:parallel` instead of
// with workers.
//
// `map.ts` is thirty lines: a second file, `workerData` wiring, slot numbers
// handed out by `postMessage` and a message count to know when it is done.
// This is one call, and the difference is not only the writing. The body is
// compiled into a thread entry point, so it inlines and vectorises exactly as
// the serial loop does, and the pool is persistent, so nothing here pays for a
// thread the way `new Worker` does.
//
// The same eight million doubles and the same twenty-four `Math.sqrt` steps,
// so the checksum is `map.ts`'s and rayon's.
import { parMap } from "ferrits:parallel";

const N = 8_000_000;

const data = new Float64Array(N);
for (let i = 0; i < N; i++) data[i] = i;

const start = Date.now();
const out = parMap(data, (x) => {
  let y = x;
  for (let k = 0; k < 24; k++) y = Math.sqrt(y + 1.0) * 1.5;
  return y;
});
const ms = Date.now() - start;

let sum = 0;
for (let i = 0; i < N; i++) sum += out[i]!;
console.log("parallel_map_ms:" + ms);
console.log("check:" + Math.round(sum));
