// A private field holding a function, called through the field: Hono's
// `this.#notFoundHandler(c)` and `this.#cachedBody("text")`.

type Handler = (n: number) => string;

class Router {
  #fallback: Handler = (n) => `fallback ${n}`;
  #cached = (key: string): string => `cached ${key}`;
  #maybe: Handler | undefined;

  set(h: Handler): void {
    this.#fallback = h;
  }

  render(n: number): string {
    this.#maybe ??= (k: number) => `lazy ${k}`;
    return [this.#fallback(n), this.#cached("text"), this.#maybe(n + 1)].join(" / ");
  }

  copy(): Router {
    const r = new Router();
    r.#fallback = this.#fallback;
    return r;
  }
}

const r = new Router();
console.log(r.render(1));
r.set((n) => `custom ${n * 2}`);
console.log(r.render(2));
console.log(r.copy().render(3));

// A test on the private field narrows it the way one on a public field does.
class Guarded {
  #hook: Handler | undefined;
  constructor(hook?: Handler) {
    this.#hook = hook;
  }
  run(n: number): string {
    if (this.#hook) return this.#hook(n);
    if (this.#hook !== undefined) return "unreachable";
    return "none";
  }
}
console.log(new Guarded().run(1), new Guarded((n) => `hook ${n}`).run(2));
