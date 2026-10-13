// `finally` waits on what its callback answers before it hands the outcome on:
// a promise is awaited, a rejection of it replaces the outcome, and anything
// else is let go. Each line counts microtask turns beside the chain under
// test, because the specification writes `finally` as a `then` that answers
// `PromiseResolve(f()).then(...)`: what follows the chain runs four turns after
// its source settles where what follows a `then` runs two, and three after
// whatever the callback answered settles.
export {};

const log: string[] = [];
function turns(n: number): Promise<void> {
  let t: Promise<void> = Promise.resolve();
  for (let i = 1; i <= n; i++) {
    t = t.then(() => {
      log.push("t" + i);
    });
  }
  return t;
}
function later(n: number): Promise<void> {
  let t: Promise<void> = Promise.resolve();
  for (let i = 0; i < n; i++) t = t.then(() => {});
  return t;
}
function text(n: number): Promise<string> {
  return later(n).then(() => "text " + n);
}
async function shown(label: string, n: number, start: () => void): Promise<void> {
  const done = turns(n);
  start();
  await done;
  console.log(label + ":", log.join(" "));
  log.length = 0;
}
const failed = (e: unknown): string => "caught " + (e instanceof Error ? e.name + " " + e.message : String(e));

// What the callback answers, over a source that fulfils.
await shown("nothing", 6, () => {
  const p = Promise.resolve(1);
  p.finally(() => {
    log.push("f");
  }).then((v) => log.push("finally " + v));
  p.then(() => {
    log.push("then");
  }).then(() => log.push("then twice"));
});
await shown("a value", 6, () => {
  Promise.resolve(2)
    .finally(() => 99)
    .then((v) => log.push("finally " + v));
});
await shown("a settled promise", 6, () => {
  Promise.resolve(3)
    .finally(() => Promise.resolve("ignored"))
    .then((v) => log.push("finally " + v));
});
await shown("a later promise", 9, () => {
  Promise.resolve(4)
    .finally(() => {
      log.push("f");
      return later(3);
    })
    .then((v) => log.push("finally " + v));
});
await shown("a promise of text", 9, () => {
  Promise.resolve([5, 6])
    .finally(() => text(2))
    .then((v) => log.push("finally " + v.length));
});
await shown("an async callback", 9, () => {
  Promise.resolve(7)
    .finally(async () => {
      log.push("f");
      await later(2);
      log.push("f done");
    })
    .then((v) => log.push("finally " + v));
});

// Over a source that rejects, the reason is handed on at the same distance.
await shown("rejected, nothing", 6, () => {
  Promise.reject<number>(new Error("boom"))
    .finally(() => {
      log.push("f");
    })
    .catch((e) => log.push(failed(e)));
});
await shown("rejected, a later promise", 9, () => {
  Promise.reject<number>(new Error("boom"))
    .finally(() => later(3))
    .catch((e) => log.push(failed(e)));
});
await shown("rejected with a string", 6, () => {
  Promise.reject<number>("a string")
    .finally(() => later(1))
    .catch((e) => log.push(failed(e)));
});

// A rejection of what the callback answered replaces either outcome, and a
// throw from the callback rejects without the wait.
await shown("replaces a value", 9, () => {
  Promise.resolve(8)
    .finally(() =>
      later(2).then(() => {
        throw new RangeError("from finally");
      }),
    )
    .then(
      (v) => log.push("not reached " + v),
      (e) => log.push(failed(e)),
    );
});
await shown("replaces a reason", 6, () => {
  Promise.reject<number>(new Error("first"))
    .finally(() => Promise.reject(new TypeError("second")))
    .catch((e) => log.push(failed(e)));
});
await shown("throws", 6, () => {
  Promise.resolve(9)
    .finally(() => {
      throw new Error("thrown");
    })
    .catch((e) => log.push(failed(e)));
});

// A promise that may not be there, and a block that answers one on some
// paths only.
function maybe(wait: boolean): Promise<void> | undefined {
  return wait ? later(2) : undefined;
}
for (const wait of [true, false]) {
  await shown("maybe " + wait, 8, () => {
    Promise.resolve("v")
      .finally(() => maybe(wait))
      .then((v) => log.push("finally " + v));
  });
  await shown("some paths " + wait, 8, () => {
    Promise.resolve("v")
      .finally(() => {
        if (wait) return later(3);
      })
      .then((v) => log.push("finally " + v));
  });
}

// A union of a value and a promise of one, and a value the type says nothing
// about: which it is, is the value's to say.
function either(wait: boolean): string | Promise<string> {
  return wait ? text(1) : "now";
}
function anything(kind: number): unknown {
  if (kind === 0) return later(2);
  if (kind === 1) return "plain";
  if (kind === 2) return text(3);
  return undefined;
}
for (const wait of [true, false]) {
  await shown("either " + wait, 8, () => {
    Promise.resolve(true)
      .finally(() => either(wait))
      .then((v) => log.push("finally " + v));
  });
}
for (let kind = 0; kind < 4; kind++) {
  await shown("anything " + kind, 9, () => {
    Promise.resolve(kind)
      .finally(() => anything(kind))
      .then((v) => log.push("finally " + v));
  });
}

// A function value in place of an arrow, two in a row, and one inside
// another.
let cleaned = 0;
function cleanup(): Promise<void> {
  cleaned++;
  return later(1);
}
async function cleanupAsync(): Promise<void> {
  await later(1);
  cleaned++;
}
function count(): number {
  return ++cleaned;
}
await shown("named", 10, () => {
  Promise.resolve("a")
    .finally(cleanup)
    .then((v) => log.push("promise " + v + cleaned));
  Promise.resolve("b")
    .finally(cleanupAsync)
    .then((v) => log.push("async " + v + cleaned));
  Promise.resolve("c")
    .finally(count)
    .then((v) => log.push("number " + v + cleaned));
});
await shown("in a row", 12, () => {
  Promise.resolve(1)
    .finally(() => {
      log.push("first");
      return later(1);
    })
    .finally(() => {
      log.push("second");
    })
    .then((v) => log.push("chain " + v));
  Promise.resolve(2)
    .finally(() =>
      Promise.resolve().finally(() => {
        log.push("inner");
        return later(1);
      }),
    )
    .then((v) => log.push("nested " + v));
});

// The shape a program closes its resources in: the result survives the
// cleanup, and the cleanup has finished by the time the result is read.
class Store {
  open = true;
  flushed = 0;
  close(): void {
    this.open = false;
  }
  async flush(): Promise<void> {
    await later(2);
    this.flushed++;
  }
}
const store = new Store();
function work(fail: boolean): Promise<number> {
  return fail ? Promise.reject(new Error("work failed")) : Promise.resolve(7);
}
const result = await work(false).finally(() => {
  store.close();
  return store.flush();
});
console.log(result, store.open, store.flushed);
try {
  await work(true).finally(() => store.flush());
} catch (e) {
  console.log(failed(e), store.flushed);
}
