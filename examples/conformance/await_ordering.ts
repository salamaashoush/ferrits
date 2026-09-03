// What `await` costs even when there is nothing to wait for.
//
// `await` yields. Not "yields if the promise has not settled": always. A body
// that awaits an already-resolved promise comes back on a later turn, so
// whatever the caller does after starting it runs first. That is the whole of
// this file, and it is here because the runtime got it wrong for the sake of a
// fast path that skipped the turn whenever the promise had already settled.
// Every other async example passed while it did, which is why this one exists.
//
// The counterpart is that a `then` reaction must *not* yield twice. It is
// registered on its source in the turn it was written and its body is an
// `await` of that source, so the turn it owes was spent at registration;
// yielding again would put it behind an `await` of the same promise written
// after it, which is backwards. Both halves are below and they pull opposite
// ways, which is why neither can be got right by guessing.

// ------------------------------------------------- an await that need not wait

// A list per section: assigning to `length` is a compile error here, so each
// one gets its own rather than being emptied.
const first: string[] = [];
async function resolved(): Promise<void> {
  first.push("body start");
  await Promise.resolve(1);
  first.push("after await of a resolved promise");
}

const a = resolved();
first.push("caller after the call");
await a;
console.log(first.join(" | "));

// A value that is not a promise at all is wrapped in a resolved one, so it
// yields exactly the same turn.
const second: string[] = [];
async function plain(): Promise<void> {
  second.push("body start");
  await 1;
  second.push("after await of a number");
  await "text";
  second.push("after await of a string");
}
const b = plain();
second.push("caller after the call");
await b;
console.log(second.join(" | "));

// Two bodies interleave one await at a time, which only holds if every await
// yields. With a fast path each would have run to completion in turn.
const third: string[] = [];
async function counting(name: string): Promise<void> {
  for (let i = 0; i < 3; i++) {
    await Promise.resolve(i);
    third.push(name + i);
  }
}
await Promise.all([counting("a"), counting("b")]);
console.log(third.join(" "));

// ------------------------------------------------------ and one that must not

function later(v: number, ms: number): Promise<number> {
  return new Promise<number>((resolve) => {
    setTimeout(() => {
      resolve(v);
    }, ms);
  });
}

// The reactions are registered before the `await` is written, so they resume
// before it, and the callbacks still run in a later turn than the `then` that
// registered them.
const fourth: string[] = [];
const shared = later(5, 2);
shared.then((v: number): number => {
  fourth.push("reaction one " + v);
  return v;
});
shared.then((v: number): number => {
  fourth.push("reaction two " + v);
  return v;
});
fourth.push("registered");
fourth.push("awaited " + (await shared));
console.log(fourth.join(" | "));

// The same against a promise that has already settled: the callback is still a
// turn away, so "after" comes first.
const fifth: string[] = [];
const done = Promise.resolve(7);
done.then((v: number): number => {
  fifth.push("reaction on a settled promise " + v);
  return v;
});
fifth.push("after then");
await done;
fifth.push("after await");
console.log(fifth.join(" | "));

// ---------------------------------------------- an async generator's own turn

// `yield` in an async generator waits on its value before handing it over,
// which is what `AsyncGeneratorYield` does and where the second of the two
// turns a consumer spends per step comes from. So anything awaiting alongside
// the loop interleaves between the steps rather than running behind them.
// Without that wait every value arrived a turn early and the two ran the other
// way round.
const sixth: string[] = [];
async function* stepping(): AsyncGenerator<number> {
  yield 1;
  yield 2;
}
async function alongside(): Promise<void> {
  for (let i = 1; i <= 4; i++) {
    await Promise.resolve(0);
    sixth.push("other " + i);
  }
}
async function consuming(): Promise<void> {
  for await (const v of stepping()) {
    sixth.push("step " + v);
  }
}
const steps = consuming();
const beside = alongside();
await steps;
await beside;
console.log(sixth.join(" | "));

// Top-level `await` needs the file to be a module, and this one imports
// nothing, so tsc asks for the marker rather than the import.
export {};
