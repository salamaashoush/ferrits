// A rejected promise nobody ever awaits.
//
// This printed nothing and exited zero: the rejection was swallowed and the
// error was gone. Node treats an unhandled rejection as fatal by default and
// exits non-zero, and so does this now. `ts_promise_drop` is where it belongs,
// because reaching a count of zero while still rejected is exactly the moment
// nothing can ever take the outcome.
//
// output-diverges: node prints a source excerpt and a stack trace, neither of
// which this compiler builds. The exit status and the fact that the error is
// reported at all are what this pins.
async function boom(): Promise<number> {
  throw new Error("nobody catches me");
}

// Started and abandoned. The value it rejects with dies with the promise.
boom();

console.log("kept going");
export {};
