async function main() {
  // 1. DisposableStack basic LIFO, use, adopt, defer, move, disposed
  const log: string[] = [];
  const s = new DisposableStack();
  console.log("init disposed:", s.disposed, s[Symbol.toStringTag]);

  const rNull = s.use(null);
  const rUndef = s.use(undefined);
  console.log("nullish use:", rNull, rUndef);

  const res = {
    name: "r1",
    [Symbol.dispose]() {
      log.push("use:" + this.name);
    },
  };
  const used = s.use(res);
  console.log("used same:", used === res);
  s.defer(() => log.push("defer2"));
  const adopted = s.adopt("val3", (v) => log.push("adopt:" + v));
  console.log("adopted:", adopted);

  const s2 = s.move();
  console.log("after move:", s.disposed, s2.disposed);
  s.dispose(); // no-op on already-moved stack
  s2.dispose();
  s2.dispose(); // idempotent
  console.log("after dispose:", s2.disposed, "order:", log.join(","));

  try {
    s2.defer(() => {});
    console.log("FAIL defer after dispose");
  } catch (e) {
    console.log("defer after dispose:", e instanceof ReferenceError);
  }

  // 2. Integration with `using` statement
  const ulog: string[] = [];
  {
    using scoped = new DisposableStack();
    scoped.defer(() => ulog.push("a"));
    scoped.defer(() => ulog.push("b"));
    ulog.push("body");
  }
  console.log("using stack:", ulog.join(","));

  // 3. SuppressedError chaining in DisposableStack
  const s3 = new DisposableStack();
  s3.defer(() => {
    throw new Error("first-added");
  });
  s3.defer(() => {
    throw new Error("second-added");
  });
  try {
    s3.dispose();
    console.log("FAIL suppressed");
  } catch (e) {
    console.log(
      "suppressed:",
      e instanceof SuppressedError,
      ((e as SuppressedError).error as Error).message,
      ((e as SuppressedError).suppressed as Error).message,
    );
  }

  // 4. AsyncDisposableStack basic LIFO, use, adopt, defer, move, disposeAsync
  const alog: string[] = [];
  const as1 = new AsyncDisposableStack();
  console.log("async init:", as1.disposed, as1[Symbol.toStringTag]);
  as1.use({
    async [Symbol.asyncDispose]() {
      alog.push("async-use1");
    },
  });
  as1.defer(async () => {
    alog.push("async-defer2");
  });
  const aad = as1.adopt(99, async (v) => {
    alog.push("async-adopt:" + v);
  });
  console.log("async adopted:", aad);
  const as2 = as1.move();
  console.log("async moved:", as1.disposed, as2.disposed);
  await as2.disposeAsync();
  await as2.disposeAsync();
  console.log("async order:", alog.join(","), as2.disposed);

  // 5. AsyncDisposableStack SuppressedError chaining
  const as3 = new AsyncDisposableStack();
  as3.defer(async () => {
    throw new Error("async-first");
  });
  as3.defer(async () => {
    throw new Error("async-second");
  });
  try {
    await as3.disposeAsync();
    console.log("FAIL async suppressed");
  } catch (e) {
    console.log(
      "async suppressed:",
      e instanceof SuppressedError,
      ((e as SuppressedError).error as Error).message,
      ((e as SuppressedError).suppressed as Error).message,
    );
  }
}

main();
