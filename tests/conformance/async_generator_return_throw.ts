// `return()` and `throw(e)` on an async generator queue behind any step still
// running and resume the body at its `yield`: to leave through its `finally`
// blocks, which may await and yield again, or to throw there, where it may
// catch it. Through a `yield*` the inner generator is asked, and one never
// started finishes without running.
async function* counter(): AsyncGenerator<number> {
  try {
    yield 1;
    yield 2;
  } finally {
    await Promise.resolve();
    console.log("counter finally");
  }
}
async function* catcher(): AsyncGenerator<string> {
  for (;;) {
    try {
      yield "waiting";
    } catch (e) {
      console.log("caught", (e as Error).message);
      yield "recovered";
      return;
    }
  }
}
async function* stubborn(): AsyncGenerator<number> {
  try { yield 1; } finally { yield 99; }
}
async function* outer(): AsyncGenerator<string> {
  try { yield* catcher(); } finally { console.log("outer finally"); }
}
async function* closing(): AsyncGenerator<number> {
  try { yield* counter(); } finally { console.log("closing finally"); }
}
async function main(): Promise<void> {
  const g = counter();
  console.log((await g.next()).value, JSON.stringify(await g.return(undefined)), JSON.stringify(await g.next()));
  const fresh = counter();
  console.log(JSON.stringify(await fresh.return(undefined)), JSON.stringify(await fresh.next()));
  const c = catcher();
  console.log((await c.next()).value, JSON.stringify(await c.throw(new Error("boom"))), JSON.stringify(await c.next()));
  const u = catcher();
  try { await u.throw(new Error("before start")); } catch (e) { console.log("caller got", (e as Error).message); }
  console.log(JSON.stringify(await u.next()));
  const s = stubborn();
  console.log((await s.next()).value, JSON.stringify(await s.return(undefined)), JSON.stringify(await s.next()));
  const o = outer();
  console.log((await o.next()).value, JSON.stringify(await o.throw(new Error("through"))), JSON.stringify(await o.next()), JSON.stringify(await o.next()));
  const q = counter();
  const first = q.next();
  const queued = q.return(undefined);
  console.log(JSON.stringify(await first), JSON.stringify(await queued));
  const d = closing();
  console.log((await d.next()).value, JSON.stringify(await d.return(undefined)));
  const t = counter();
  await t.next();
  try { await t.throw(new Error("uncaught")); } catch (e) { console.log("rejected", (e as Error).message); }
  console.log(JSON.stringify(await t.next()));
}
main();
