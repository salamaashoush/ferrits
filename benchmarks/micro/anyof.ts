// `Promise.any` where the winner comes last and everything else rejects, which
// is the fallback shape: try every mirror, take the first that answers.
//
// The wait looked at every input after every turn of the loop and one settles
// per turn, so it was quadratic: fifty thousand took two and a quarter seconds
// against node's ninety-nine milliseconds. Each input reports into a count.
const N = 50000;
const start = Date.now();
const all: Promise<number>[] = [];
for (let i = 0; i < N - 1; i++) {
  all.push(new Promise<number>((_, bad) => { setTimeout(() => bad(new Error("no")), 1); }));
}
all.push(new Promise<number>((resolve) => { setTimeout(() => resolve(7), 60); }));
const got = await Promise.any(all);
console.log("anyof:" + (Date.now() - start));
console.log("check:" + got);
