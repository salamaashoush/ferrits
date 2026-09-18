// `AbortSignal.timeout(ms)` answers a signal whose reason is node's
// `TimeoutError`, "The operation was aborted due to timeout", once the timer
// has run. Bun writes "The operation timed out." for the same signal, and
// node is the contract, so the message is printed under `bun-diverges` in
// `tests/conformance/fetch_request_init.ts` and only the name here.
const signal = AbortSignal.timeout(5);

console.log(signal.aborted);
signal.addEventListener("abort", () => {
  console.log(signal.aborted, (signal.reason as Error).name);
});
