// The parts of the promise surface that are not `await` on a call, and the
// loop form that waits on each turn.
//
// `Promise.allSettled` and `Promise.any` are deliberately absent: the first
// needs a union type for its result and the second rejects with an
// AggregateError, and neither is something this compiler can write. Both are
// compile errors that say so.

function later(v: number, ms: number): Promise<number> {
  return new Promise<number>((resolve) => { setTimeout(() => { resolve(v); }, ms); });
}

function labelled(s: string, ms: number): Promise<string> {
  return new Promise<string>((resolve) => { setTimeout(() => { resolve(s); }, ms); });
}

// A promise that rejects after a turn, so `allSettled` has to wait for it
// rather than seeing it already settled.
async function failing(m: string): Promise<number> {
  await later(0, 1);
  throw new Error(m);
}

async function main(): Promise<void> {
  // A rejection has no value type: nothing ever comes back out of it.
  try {
    await Promise.reject(new Error("rejected on purpose"));
    console.log("unreachable");
  } catch (e) {
    console.log("reject:", (e instanceof Error ? e.message : String(e)));
  }

  // The first to settle wins, whichever way it settles.
  console.log("race:", await Promise.race([later(1, 40), later(2, 5), later(3, 70)]));
  console.log("race settled:", await Promise.race([Promise.resolve(9), later(8, 30)]));

  try {
    await Promise.race([later(1, 40), Promise.reject(new Error("lost"))]);
    console.log("unreachable");
  } catch (e) {
    console.log("race reject:", (e instanceof Error ? e.message : String(e)));
  }

  // `Promise.all` keeps input order rather than completion order.
  const all = await Promise.all([later(1, 30), later(2, 5), later(3, 15)]);
  console.log("all:", all.join(","));

  // Counted values survive the round trip: what a promise settles with is the
  // promise's until it is dropped, and every `await` of it takes one of its
  // own. Getting that wrong leaked a string per await.
  const words = await Promise.all([labelled("a", 10), labelled("b", 5)]);
  console.log("words:", words.join("|"));

  // `for await` waits on each element in turn, so the index and the running
  // total both live across the suspension.
  let total = 0;
  let order = "";
  for await (const v of [later(1, 30), later(2, 5), later(3, 15)]) {
    total = total + v;
    order = order + v;
  }
  console.log("for await:", order, total);

  // The same loop over values that are already settled never suspends at all.
  let quick = 0;
  for await (const v of [Promise.resolve(4), Promise.resolve(5)]) { quick = quick + v; }
  console.log("quick:", quick);

  // A throw out of a `for await` body still unwinds through the frames the
  // loop was holding.
  try {
    for await (const v of [later(1, 5), later(2, 10)]) {
      if (v === 2) { throw new Error("stopped at " + v); }
    }
  } catch (e) {
    console.log("for await threw:", (e instanceof Error ? e.message : String(e)));
  }

  // `Promise.allSettled` waits for every input and reports each outcome as an
  // object rather than throwing on the first rejection. Its result type is the
  // discriminated union `tests/conformance/discriminated_unions.ts` covers,
  // and the loop that builds those objects is emitted by the compiler because
  // this shape is generic: `value` is whatever was passed at the call, and its
  // representation is decided per call site, so C would have nothing to write
  // into that slot. A shape whose fields are fixed is a different case and the
  // runtime does lay those out; `crates/ferrits/src/api/record.rs` is where they are declared
  // and what `abi-check` holds them to.
  const settled = await Promise.allSettled([later(1, 5), failing("nope"), later(3, 1)]);
  console.log("settled:", settled.length);
  for (const r of settled) {
    if (r.status === "fulfilled") {
      console.log("  fulfilled", r.value);
    } else {
      console.log("  rejected", r.reason.message);
    }
  }
  // The discriminant read off an un-narrowed union comes from the tag the
  // object carries, not from a field.
  console.log("statuses:", settled.map((r): string => r.status).join(","));

  // Every input counts as handled, so a rejection allSettled reports is not
  // also an unhandled one.
  const allBad = await Promise.allSettled([failing("a"), failing("b")]);
  console.log("all rejected:", allBad.length, allBad[0]?.status, allBad[1]?.status);

  const none: Promise<number>[] = [];
  console.log("empty:", (await Promise.allSettled(none)).length);

  // `Promise.any` answers with the first input to *fulfil*, and only rejects
  // once every one of them has. The waiting is the same poll `race` drives,
  // with the settled test inverted, so the answer is the first in time rather
  // than the first by position.
  console.log("any:", await Promise.any([failing("a"), later(2, 5), later(3, 1)]));
  console.log("any single:", await Promise.any([later(7, 1)]));

  // All rejected: an `AggregateError` holding every reason, in order. Its
  // `message` is not checked here because node and bun disagree about what it
  // says, and this file has to match both.
  try {
    await Promise.any([failing("x"), failing("y"), failing("z")]);
  } catch (e) {
    if (e instanceof AggregateError) {
      console.log("aggregate errors:", e.errors.length);
      console.log("reasons:", e.errors.map((r): string => r.message).join(","));
      console.log("is an Error:", e instanceof Error);
    }
  }

  // `Promise.withResolvers` hands back the promise and the two closures that
  // settle it, rather than taking an executor to hand them to. `resolve` and
  // `reject` are ordinary function-typed fields, so calling one is a call
  // through the closure the field holds and not a method call at all.
  const w = Promise.withResolvers<number>();
  w.resolve(11);
  console.log("withResolvers:", await w.promise);

  const bad = Promise.withResolvers<string>();
  bad.reject(new Error("rejected by hand"));
  try {
    console.log(await bad.promise);
  } catch (e) {
    console.log("withResolvers rejected:", (e instanceof Error ? e.message : String(e)));
  }

  // Settled from a later turn, which is what the shape is for: the closure
  // outlives the call that made it.
  const slow = Promise.withResolvers<number>();
  setTimeout(() => { slow.resolve(12); }, 1);
  console.log("withResolvers later:", await slow.promise);

  // `p.then(f)` is `await` through a different door rather than a second
  // suspension mechanism: it becomes a task whose only `await` is of `p`, so
  // parking, resuming and turning a throw into a rejected promise are the
  // machinery `await` already has.
  console.log("then:", await later(4, 1).then((v: number): number => v * 10));
  console.log("chained:", await later(2, 1)
    .then((v: number): number => v + 1)
    .then((v: number): number => v * 3));

  // A reaction does not run in the turn that registered it, but it does
  // register in that turn. Both halves are observable: "after" comes first,
  // and the two reactions come before the `await` written after them.
  const shared = later(5, 2);
  shared.then((v: number): number => { console.log("  reaction one", v); return v; });
  shared.then((v: number): number => { console.log("  reaction two", v); return v; });
  console.log("registered");
  console.log("awaited after reactions:", await shared);

  // A rejected source skips the callback and rejects the chained promise,
  // which is what `then` with no rejection handler does.
  try {
    await failing("no callback for this").then((v: number): number => v);
  } catch (e) {
    console.log("then propagated:", (e instanceof Error ? e.message : String(e)));
  }

  // A callback that throws rejects the chained promise the same way.
  try {
    await later(6, 1).then((v: number): number => {
      throw new Error("thrown by the callback at " + v);
    });
  } catch (e) {
    console.log("then callback threw:", (e instanceof Error ? e.message : String(e)));
  }

  // `catch` and `finally` are the same reaction as `then`, differing only in
  // which settlement runs the callback and what the chained promise answers
  // with. `catch` gets a pad that stops the exception; `finally` gets one that
  // runs its callback and rethrows, so the reason carries on unchanged.
  console.log("caught:", await failing("handled").catch((e: Error): number => e.message.length));
  console.log("catch passthrough:", await later(7, 1).catch((): number => -1));
  console.log("finally ok:", await later(3, 1).finally(() => { console.log("  cleanup A"); }));
  try {
    await failing("still throws").finally(() => { console.log("  cleanup B"); });
  } catch (e) {
    console.log("finally rethrew:", (e instanceof Error ? e.message : String(e)));
  }

  // Chained, which is what the surface is for.
  console.log("chain:", await failing("chained")
    .catch((e: Error): number => e.message.length)
    .then((v: number): number => v * 10)
    .finally(() => { console.log("  cleanup C"); }));

  // A handler that throws rejects the chained promise, and a `finally`
  // callback that throws replaces the reason, both as in JavaScript.
  try {
    await failing("first").catch((e: Error): number => {
      throw new Error("handler saw " + e.message);
    });
  } catch (e) {
    console.log("handler threw:", (e instanceof Error ? e.message : String(e)));
  }
  try {
    await later(1, 1).finally(() => { throw new Error("thrown by finally"); });
  } catch (e) {
    console.log("finally threw:", (e instanceof Error ? e.message : String(e)));
  }

  // An executor may take `reject` as well as `resolve`. One that names only
  // `resolve` still type checks, and is handed only the argument it declares.
  const viaExecutor = new Promise<number>(
    (res: (v: number) => void, rej: (e: Error) => void) => {
      rej(new Error("executor rejected"));
    },
  );
  try {
    console.log(await viaExecutor);
  } catch (e) {
    console.log("executor:", (e instanceof Error ? e.message : String(e)));
  }
}

await main();

// A promise that settles with nothing. Its callback takes no argument, which
// is not the same shape the other three take: offering the parameter anyway
// made a lambda with a `void` one, and `void` is not a value LLVM has a
// register for. All four reactions over one used to emit a module that did
// not verify.
async function nothing(): Promise<void> {}
async function refusing(): Promise<void> {
  throw new Error("refused");
}
let trail = "";
await nothing().then((): void => { trail += "then "; });
await refusing().catch((): void => { trail += "catch "; });
await nothing().finally((): void => { trail += "finally "; });
await refusing().catch((): void => { trail += "both "; }).finally((): void => { trail += "after"; });
console.log("void reactions:", trail);

// Top-level `await` needs the file to be a module, which `tsc --strict`
// enforces and the engines infer.
export {};
