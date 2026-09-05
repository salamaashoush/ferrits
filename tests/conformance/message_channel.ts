// `new MessageChannel()`: two ports joined to each other with no thread
// between them.
//
// The conversation under it is the one a worker has, with no thread: both ends
// drain this loop, there is no `online` and no `exit`, and the module top
// level a worker would run is never called. What that buys is that a channel
// and a worker's port are one mechanism, so a message crosses one exactly as
// it crosses the other, copy and all.
//
// Both ends are `MessagePort`s, so which end a value stands for cannot be told
// from the object it names. A `MessagePort` is therefore the conversation and
// a side, which is what lets `port1.postMessage` deliver to `port2`.
//
// One port receives at a time, and the second channel starts only once the
// first is done with. Which of two ports on one loop is drained first is
// node's own scheduling rather than either port's order; each port's own
// messages arrive in the order they were sent in both, which is the thing a
// port promises.
import { MessageChannel, receiveMessageOnPort } from "node:worker_threads";

interface Job {
  id: number;
  tags: string[];
}

const jobs = new MessageChannel();
const flags = new MessageChannel();

// A `boolean` is neither a double nor a pointer, so it travels as neither: it
// has an emit shape of its own, and calling a listener through the wrong one
// would read the value out of the wrong register.
flags.port2.on("message", (on: boolean) => {
  console.log("flag " + (on ? "on" : "off"));
  if (!on) flags.port2.close();
});
flags.port2.on("close", () => console.log("flags closed"));

// What each end may send is read off the annotation the *other* end's listener
// wrote, which is the same rule a worker's pair follows. Here both files are
// one, so it reads like an ordinary inference; across a worker it is the thing
// only whole-program compilation can do.
jobs.port2.on("message", (j: Job) => {
  console.log("port2 heard " + j.id + " [" + j.tags.join("+") + "]");
  if (j.id === 0) {
    jobs.port2.close();
    // Only once the first channel is done with, so which port the loop drains
    // first is never the question.
    flags.port1.postMessage(true);
    flags.port1.postMessage(1 > 2);
  }
});

jobs.port1.postMessage({ id: 1, tags: ["a", "b"] });
jobs.port1.postMessage({ id: 2, tags: [] });

// Taken rather than delivered, which is the second consumer of the same list
// the loop drains: the listener above never sees this one.
const drained = receiveMessageOnPort(jobs.port2);
console.log("drained " + (drained === undefined ? "none" : String(drained.message.id)));

jobs.port1.postMessage({ id: 0, tags: [] });

// Which end hears `close` first, which is the closing one and was measured
// rather than assumed. Posting by side index instead answered by which end the
// program called `port1`, so half the programs that close a channel saw the
// two the wrong way round.
//
// The timer is not decoration: node gives the far end's `close` a turn of its
// own and lets the loop end before it where there is nothing else to do, and a
// completion drain here takes both at once. That difference is written down in
// `NEXT-CONCURRENCY.md` and is what this keeps out of the way of.
// A channel of its own and started after everything above is done with, so
// which of two ports the loop drains first is never the question here either.
setTimeout(() => {
  const ends = new MessageChannel();
  ends.port1.on("close", () => console.log("close p1"));
  ends.port2.on("close", () => console.log("close p2"));
  ends.port2.on("message", (n: number) => {
    console.log("closing after", n);
    ends.port2.close();
  });
  ends.port1.postMessage(1);
  setTimeout(() => console.log("turn over"), 20);
}, 20);
