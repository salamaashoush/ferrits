// A hundred thousand promises awaited together, each settled by its own timer.
// This is the shape of any fan-out: start the work, then `Promise.all` it.
//
// `ts_promise_all` used to answer "are any still pending" by looking at every
// input after every turn of the loop, and one timer settles per turn, so the
// wait was quadratic: seven seconds here against node's fifty milliseconds,
// and the whole of it was the rescan. Each input reports into a count now.
const N = 100000;
const start = Date.now();
const all: Promise<number>[] = [];
for (let i = 0; i < N; i++) {
  all.push(new Promise<number>((resolve) => { setTimeout(() => resolve(i), 1); }));
}
const got = await Promise.all(all);
console.log("awaitmany:" + (Date.now() - start));
console.log("check:" + got.length);
