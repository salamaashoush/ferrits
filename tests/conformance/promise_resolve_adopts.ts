// `Promise.resolve` answers a promise as itself and settles with what a
// promise in a union settles with.
async function settle(v: string | Promise<string>): Promise<string> {
  return Promise.resolve(v);
}
const p = Promise.resolve("inner");
const same = Promise.resolve(p);
console.log(same === p);
settle("plain").then(console.log);
settle(Promise.resolve("promised")).then(console.log);
const either: number | Promise<number> = Math.random() > 2 ? 1 : Promise.resolve(2);
Promise.resolve(either).then((n) => console.log(n + 1));
export {};
