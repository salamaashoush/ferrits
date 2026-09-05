interface Env {
  name: string;
}

class Ctx<E extends Env = any> {
  env: E;
  constructor(env: E) {
    this.env = env;
  }
  who(): string {
    return this.env.name;
  }
}

type Handler<E extends Env = any> = (c: Ctx<E>) => string;

const base: Env = { name: "hono" };
const c: Ctx = new Ctx(base);
const h: Handler = (x) => x.who();
console.log(h(c));
