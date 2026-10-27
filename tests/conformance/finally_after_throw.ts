// A `finally` runs after a `catch` that throws, and one that suspends while an
// exception passes through it throws that same exception once it resumes,
// whatever the loop raised and caught in between.
function sync(): void {
  try { throw new Error("first"); } catch (e) { throw new Error("from catch " + (e as Error).message); } finally { console.log("sync finally"); }
}
try { sync(); } catch (e) { console.log("caught", (e as Error).message); }
const tick = (): Promise<void> => new Promise<void>((r) => setTimeout(r, 1));
async function a(): Promise<void> {
  try { throw new Error("first"); } catch (e) { throw new Error("from catch " + (e as Error).message); } finally { await tick(); console.log("a finally"); }
}
async function b(): Promise<void> {
  try {
    try { throw new Error("inner"); } finally { await tick(); console.log("b inner finally"); }
  } finally { await tick(); console.log("b outer finally"); }
}
async function c(): Promise<number> {
  try {
    try { throw new Error("caught later"); } finally { await tick(); }
  } catch (e) { console.log("c caught", (e as Error).message); return 1; }
}
async function noisy(): Promise<void> {
  try { throw new Error("kept"); } finally {
    await tick();
    try { throw new Error("other"); } catch { console.log("noisy swallowed other"); }
  }
}
async function main(): Promise<void> {
  for (const f of [a, b, noisy]) {
    try { await f(); } catch (e) { console.log("rejected", (e as Error).message); }
  }
  console.log(await c());
}
main();
