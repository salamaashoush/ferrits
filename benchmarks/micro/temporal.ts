// `Temporal` as a `lib/` module against node's own, which is Rust behind a
// C++ boundary. Six loops rather than one: construction, arithmetic over an
// instant, the text it writes, the same two over a `PlainDate`, and the zone
// lookup a `ZonedDateTime` pays on every answer.
//
// The instants come from `Date.prototype.toTemporalInstant`, which is the one
// member of this surface that lives on another one.
const N = 200000;
const began = Date.now();
let t = Date.now();
let ns = 0n;
for (let i = 0; i < N; i++) { ns += new Date(i).toTemporalInstant().epochNanoseconds; }
const a1 = "instant-new:" + (Date.now() - t);

const base = Temporal.Instant.fromEpochMilliseconds(1700000000000);
t = Date.now();
let n = 0;
for (let i = 0; i < N; i++) { n += base.add({ seconds: i }).epochMilliseconds % 7; }
const a2 = "instant-add:" + (Date.now() - t);

t = Date.now();
let l = 0;
for (let i = 0; i < N; i++) { l += base.add({ seconds: i }).toString().length; }
const a3 = "instant-str:" + (Date.now() - t);

const day = Temporal.PlainDate.from("2024-03-15");
t = Date.now();
let m = 0;
for (let i = 0; i < N; i++) { m += day.add({ days: i }).day; }
const a4 = "plaindate-add:" + (Date.now() - t);

t = Date.now();
let q = 0;
for (let i = 0; i < N; i++) { q += day.add({ days: i }).toString().length; }
const a5 = "plaindate-str:" + (Date.now() - t);

const zoned = Temporal.ZonedDateTime.from("2024-03-15T10:00:00-04:00[America/New_York]");
t = Date.now();
let w = 0;
for (let i = 0; i < N; i++) { w += zoned.add({ hours: i }).hour; }
const a6 = "zoned-add:" + (Date.now() - t);
// The whole of it first, because the runner reads the first line as the
// number and the last as the checksum; the six between are the breakdown.
console.log("temporal:" + (Date.now() - began));
for (const line of [a1, a2, a3, a4, a5, a6]) console.log(line);
console.log("check:" + (ns % 1000n) + " " + n + " " + l + " " + m + " " + q + " " + w);
