// `await` of a promise that may not be there still gives up the turn when it
// is not: the absence is awaited as any value that is not a promise is, so
// what follows the `await` runs after what was already queued, as it does
// where the promise is there.
export {};

const log: string[] = [];
async function waits(label: string, p: Promise<void> | undefined): Promise<void> {
  log.push(label + " before");
  await p;
  log.push(label + " after");
}
async function handler(label: string, run: (() => Promise<void> | undefined) | undefined): Promise<void> {
  log.push(label + " before");
  await run?.();
  log.push(label + " after");
}

void waits("absent", undefined);
log.push("sync 1");
void waits("present", Promise.resolve());
log.push("sync 2");
void handler("no handler", undefined);
void handler("handler answering nothing", () => undefined);
void handler("handler answering a promise", () => Promise.resolve());
log.push("sync 3");
await Promise.resolve();
await Promise.resolve();
console.log(log.join("\n"));
