// A method read off its object and called has no receiver: `this` is
// `undefined`, a body that never reads through it runs, and one that does
// throws the `TypeError` naming the property, where the read is.
export {};
function attempt(label: string, run: () => unknown): void {
  try {
    console.log(label, run());
  } catch (e) {
    console.log(label, e instanceof TypeError, (e as Error).message);
  }
}

const o = {
  n: 1,
  read(): number {
    return this.n;
  },
  write(v: number): void {
    this.n = v;
  },
  bump(by: number): number {
    this.n += by;
    return this.n;
  },
  twice(): number {
    return this.read() * 2;
  },
  free(a: number): number {
    return a + 1;
  },
  late(log: string[]): number {
    log.push("before");
    return this.n;
  },
  has(key: string): boolean {
    return key in this;
  },
  at(key: "n"): number {
    return this[key];
  },
  show(): number {
    console.log(this);
    return 1;
  },
};
const { read, write, bump, twice, free, late, has, at, show } = o;
attempt("read", () => read());
attempt("write", () => write(3));
attempt("bump", () => bump(1));
attempt("twice", () => twice());
attempt("free", () => free(1));
const log: string[] = [];
attempt("late", () => late(log));
attempt("has", () => has("n"));
attempt("at", () => at("n"));
attempt("show", () => show());
console.log(o.has("n"), o.at("n"));
console.log(log, o.n, o.bump(1));

interface Counter {
  n: number;
  bump(by: number): number;
}
const declared = function (this: Counter, by: number): number {
  this.n += by;
  return this.n;
};
const c: Counter = { n: 10, bump: declared };
const off = c.bump;
attempt("off", () => off(2));
console.log(c.bump(2));

class K {
  n = 1;
  bump(by: number): number {
    this.n += by;
    return this.n;
  }
}
const k = new K();
const detached = k.bump;
attempt("class", () => detached(1));
console.log(k.bump(1));
