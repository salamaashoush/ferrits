// `performance.mark` and `performance.measure`, at two sizes.
//
//   ./target/release/tsllvm build --stats examples/leaks/user_timing.ts -o /tmp/t
//   /tmp/t 200 && /tmp/t 400
//
// `live=` on the last line has to be the same at both sizes. An entry is
// counted twice over: the buffer holds one reference and whatever the program
// kept holds another, so clearing while still holding one has to leave the
// entry alive and dropping the last one has to free its name.
//
// The buffer is cleared each turn, which is what a program that measures in a
// loop does; without that the entries are not a leak but a list the program
// asked for.
const TURNS = Number(process.argv[2] ?? "200");

let seen = 0;
for (let i = 0; i < TURNS; i++) {
  const start = performance.mark("start");
  performance.mark("middle");
  const end = performance.mark("end");
  const span = performance.measure("span", "start", "end");
  seen += span.duration >= 0 ? 1 : 0;
  seen += start.name.length + end.entryType.length;

  // Every one of the three questions, each of which builds an array holding a
  // reference per entry.
  seen += performance.getEntries().length;
  seen += performance.getEntriesByName("middle").length;
  seen += performance.getEntriesByType("measure").length;

  // A held entry outliving the buffer's reference, which is what the second
  // count is for.
  performance.clearMarks("start");
  seen += start.startTime >= 0 ? 1 : 0;

  // The failure path, which throws through a name the buffer never had.
  try {
    performance.measure("bad", "no-such-mark");
  } catch (e) {
    seen += (e as Error).message.length;
  }

  performance.clearMarks();
  performance.clearMeasures();

  // A reading is a counted record built by the runtime, and all three shapes
  // build one: the two the arguments name are read and let go here, not held.
  const elu = performance.eventLoopUtilization();
  seen += performance.eventLoopUtilization(elu).idle >= 0 ? 1 : 0;
  seen += performance.eventLoopUtilization(elu, elu).active >= 0 ? 1 : 0;
}
console.log("seen:", seen > 0);
