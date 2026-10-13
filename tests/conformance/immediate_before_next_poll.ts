// An immediate queued by a callback of the poll phase runs before the loop
// polls again, however soon the next piece of work finishes. Each callback
// here queues an immediate, hands the pool more work, and then keeps the
// thread long enough for that work to be done before the loop is back.
import { stat } from "node:fs";
import { stat as statLater } from "node:fs/promises";

function spin(ms: number): void {
  const until = Date.now() + ms;
  while (Date.now() < until);
}

const log: string[] = [];

await new Promise<void>((resolve) => {
  stat(".", () => {
    setImmediate(() => log.push("immediate 1"));
    stat(".", () => {
      log.push("stat 2");
      setImmediate(() => log.push("immediate 2"));
      setImmediate(() => log.push("immediate 2b"));
      stat(".", () => {
        log.push("stat 3");
        setImmediate(() => {
          log.push("immediate 3");
          resolve();
        });
      });
      spin(15);
    });
    spin(15);
  });
});
console.log("callbacks: " + log.join(" | "));

// The same through promises, where the work's answer is a microtask of the
// poll phase's callback rather than the callback itself.
log.length = 0;
await statLater(".");
setImmediate(() => log.push("immediate 1"));
const second = statLater(".").then(() => log.push("stat 2"));
spin(15);
await second;
setImmediate(() => log.push("immediate 2"));
const third = statLater(".").then(() => log.push("stat 3"));
spin(15);
await third;
await new Promise<void>((resolve) => setImmediate(resolve));
console.log("promises: " + log.join(" | "));
