// A class whose fields are callable interfaces answering the class itself,
// each overload generic and taking a rest of handlers, assigned one lambda
// per name: Hono's `app.get` and `app.use`.
type Env = { Variables?: object };
type Input = { in?: {}; out?: {} };
class Context<E extends Env = any, P extends string = any, I extends Input = {}> {
  e?: E;
  i?: I;
  readonly path: P;
  constructor(path: P) {
    this.path = path;
  }
}
type Handler<E extends Env = any, P extends string = any> = (c: Context<E, P>) => string;
type Middleware<E extends Env = any> = (c: Context<E, string, any>) => string | undefined;

interface HandlerInterface<E extends Env = Env> {
  <P extends string>(path: P, ...handlers: Handler<E, P>[]): App<E>;
  <E2 extends Env = E>(...handlers: Handler<E2>[]): App<E>;
}
interface UseInterface<E extends Env = Env> {
  <E2 extends Env = E>(...handlers: Middleware<E2>[]): App<E>;
  <P extends string>(path: P, ...handlers: Middleware<E>[]): App<E>;
}

class App<E extends Env = Env> {
  get!: HandlerInterface<E>;
  post!: HandlerInterface<E>;
  use: UseInterface<E>;
  routes: [string, string, Handler | Middleware][] = [];
  #path = "/";
  constructor() {
    (["get", "post"] as const).forEach((method) => {
      this[method] = (first: string | Handler, ...handlers: Handler[]) => {
        if (typeof first === "string") this.#path = first;
        else handlers.unshift(first);
        for (const h of handlers) this.routes.push([method, this.#path, h]);
        return this as any;
      };
    });
    this.use = (first: string | Middleware<any>, ...handlers: Middleware<any>[]) => {
      if (typeof first === "string") this.#path = first;
      else handlers.unshift(first);
      for (const h of handlers) this.routes.push(["use", this.#path, h]);
      return this as any;
    };
  }
}

const app = new App();
app
  .use((c) => (c.path === "/" ? "root" : undefined))
  .get("/salama", (c) => `get ${c.path}`, (c) => `again ${c.path}`)
  .post((c) => `post ${c.path}`);
for (const [method, path, handler] of app.routes) {
  console.log(method, path, handler(new Context(path)));
}
