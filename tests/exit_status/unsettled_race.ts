// `Promise.race` over an empty array never settles, because there is nothing
// to race: the promise it returns is pending with no waiter that could resolve
// it. Same deadlock as `unsettled_await.ts`, reached without an executor.
const empty: Promise<number>[] = [];
const v = await Promise.race(empty);
console.log("unreachable", v);
export {};
