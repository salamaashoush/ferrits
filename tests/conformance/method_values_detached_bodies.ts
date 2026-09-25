// The bodies a method read as a value runs with no receiver, where they hold
// more than reads and writes through `this`: an arrow written in the method
// has the method's `this`, so it throws when it reads it and not when it is
// made; an `async` method rejects and a generator throws at the step that
// reads it; `super.m()` runs the base's body with no receiver either. Each of
// these was a module that did not link, or one refused, and a method read
// through an interface view was the first.

class Base {
  x = 5;
  m(): number {
    return 1;
  }
  n(): number {
    return this.x;
  }
  async a(): Promise<number> {
    return 7;
  }
}

class Derived extends Base {
  closing = 0;
  override m(): number {
    return super.m() + 1;
  }
  override n(): number {
    return super.n() + 1;
  }
  override async a(): Promise<number> {
    return (await super.a()) + 1;
  }
  close(): Promise<void> {
    console.log("close runs before the arrow reads");
    return new Promise<void>((resolve) => {
      this.closing = 1;
      resolve();
    });
  }
  later(): () => number {
    return () => this.closing + 1;
  }
  async wait(): Promise<number> {
    console.log("wait runs before it reads");
    return this.closing;
  }
  *items(): Generator<number> {
    yield 1;
    yield this.x;
  }
}

function report(e: unknown): void {
  console.log(e instanceof TypeError, (e as Error).message);
}

interface Closable {
  close(): Promise<void>;
}

const d = new Derived();
const view: Closable = d;
const throughView = view.close;
try {
  await throughView();
} catch (e) {
  report(e);
}

const m = d.m;
const n = d.n;
const a = d.a;
console.log(m());
try {
  n();
} catch (e) {
  report(e);
}
console.log(await a());

const close = d.close;
try {
  await close();
} catch (e) {
  report(e);
}
const later = d.later;
const reader = later();
try {
  reader();
} catch (e) {
  report(e);
}
const wait = d.wait;
await wait().catch(report);
const items = d.items;
const it = items();
console.log(it.next().value);
try {
  it.next();
} catch (e) {
  report(e);
}

await d.close();
console.log(d.m(), d.n(), await d.a(), d.closing, d.later()(), await d.wait(), [...d.items()].join(","));

export {};
