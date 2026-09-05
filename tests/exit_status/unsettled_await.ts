// An `await` that nothing can ever settle.
//
// `ts_await` drives the event loop until the promise settles, and `pump_once`
// with an empty ready queue and no timer pending returns at once. So this
// program used to spin on a core forever, with no way out: no task is ready to
// run and no timer will fire, which is exactly the state where nothing can
// change the answer.
//
// Node calls it an unfinished top-level await, prints nothing and exits 13.
// bun hangs on the same program, so this is checked against node alone rather
// than living under examples/conformance.
//
// `Promise.race` over an empty array is the same promise by a shorter route,
// and `examples/exit_status/unsettled_race.ts` pins that one.
const never = new Promise<number>((resolve: (v: number) => void) => {});
const v = await never;
console.log("unreachable", v);
export {};
