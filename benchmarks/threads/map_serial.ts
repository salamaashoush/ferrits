// The same map on one thread, which is what the parallel one has to beat.
const N = 8_000_000;
const data = new Float64Array(N);
for (let i = 0; i < N; i++) data[i] = i;

const start = Date.now();
for (let i = 0; i < N; i++) {
  let y = data[i]!;
  for (let k = 0; k < 24; k++) y = Math.sqrt(y + 1.0) * 1.5;
  data[i] = y;
}
const ms = Date.now() - start;
let sum = 0;
for (let i = 0; i < N; i++) sum += data[i]!;
console.log("serial_map_ms:" + ms);
console.log("check:" + Math.round(sum));
