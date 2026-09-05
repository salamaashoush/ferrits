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
import { MessageChannel, receiveMessageOnPort } from "node:worker_threads";

interface Job {
  id: number;
  tags: string[];
}

const ch = new MessageChannel();

// What each end may send is read off the annotation the *other* end's
// listener wrote, which is the same rule a worker's pair follows. Here both
// files are one, so it reads like an ordinary inference; across a worker it is
// the thing only whole-program compilation can do.
ch.port2.on("message", (j: Job) => {
  console.log("port2 heard " + j.id + " [" + j.tags.join("+") + "]");
  if (j.id === 0) {
    ch.port2.close();
    return;
  }
  ch.port2.postMessage({ id: -j.id, tags: [] });
});

ch.port1.on("message", (j: Job) => {
  console.log("port1 heard " + j.id);
});

// Both ends hear `close`, whichever one closed. That was measured against node
// rather than assumed.
ch.port1.on("close", () => console.log("port1 close"));
ch.port2.on("close", () => console.log("port2 close"));

ch.port1.postMessage({ id: 1, tags: ["a", "b"] });
ch.port1.postMessage({ id: 2, tags: [] });

// Taken rather than delivered, which is the second consumer of the same list
// the loop drains: the listener above never sees this one.
const drained = receiveMessageOnPort(ch.port2);
console.log("drained " + (drained === undefined ? "none" : String(drained.message.id)));

ch.port1.postMessage({ id: 0, tags: [] });
