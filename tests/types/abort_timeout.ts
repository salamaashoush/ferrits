// tsllvm-refuses: its reason is a `TimeoutError` whose message node and bun disagree about
//
// `AbortSignal.timeout(ms)` answers a signal whose reason is a `TimeoutError`,
// and the two engines write it differently: "The operation was aborted due to
// timeout" under node and "The operation timed out." under bun. That is the
// same disagreement `controller.abort()` already refuses over, one message
// further out of reach, because unlike `abort` there is no argument a caller
// could settle it with.
//
// A program that wants one arms a timer and calls `abort(reason)` from it,
// which is the reason the refusal says so.
const signal = AbortSignal.timeout(5);

console.log(signal.aborted);
