// `return(v)` and `throw(e)` resume a generator at its `yield`: to leave
// there through its `finally` blocks, which may yield again, or to throw there,
// where it may catch it; through a `yield*` the inner generator is the one
// that throws, and one never started finishes at once.
function* counter(): Generator<number, string, undefined> {
  try { yield 1; yield 2; yield 3; return "end"; } finally { console.log("counter finally"); }
}
const g = counter();
console.log(g.next().value, JSON.stringify(g.return("early")), JSON.stringify(g.next()));
const fresh = counter();
console.log(JSON.stringify(fresh.return("never started")), JSON.stringify(fresh.next()));
function* catcher(): Generator<string, number, undefined> {
  for (;;) {
    try { yield "waiting"; } catch (e) { console.log("caught", (e as Error).message); yield "recovered"; return 7; }
  }
}
const c = catcher();
console.log(c.next().value, JSON.stringify(c.throw(new Error("boom"))), JSON.stringify(c.next()));
const u = catcher();
try { u.throw(new Error("before start")); } catch (e) { console.log("caller got", (e as Error).message); }
function* outer(): Generator<string, void, undefined> {
  try { yield* catcher(); } finally { console.log("outer finally"); }
}
const o = outer();
console.log(o.next().value, JSON.stringify(o.throw(new Error("through"))), JSON.stringify(o.next()), JSON.stringify(o.next()));
function* stubborn(): Generator<number, void, undefined> {
  try { yield 1; } finally { yield 99; }
}
const s = stubborn();
console.log(s.next().value, JSON.stringify(s.return()), JSON.stringify(s.next()));
