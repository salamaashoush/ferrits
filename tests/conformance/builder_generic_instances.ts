// A builder whose type arguments only record what was built: a schema each
// route adds to and the route's path as a literal type. Neither reaches a
// value, so every instance is one class, and a handler written for one
// route's context is stored where any route's is declared.
type Env = { Variables?: object };
type ParamKeys<P extends string> = P extends `${string}:${infer K}` ? K : never;

class Req<P extends string = "/"> {
  readonly path: string;
  routeIndex = 0;
  constructor(path: string) {
    this.path = path;
  }
  param(key: ParamKeys<P>): string;
  param(key: string): string | undefined;
  param(): Record<string, string>;
  param(key?: string): string | undefined | Record<string, string> {
    const parts = this.path.split("/");
    if (key) return parts[parts.length - 1] ?? "";
    const all: Record<string, string> = {};
    all.last = parts[parts.length - 1] ?? "";
    return all;
  }
}
class Context<E extends Env = any, P extends string = any> {
  e?: E;
  req: Req<P>;
  constructor(path: string) {
    this.req = new Req<P>(path);
  }
  text(s: string): string {
    return `text:${s}`;
  }
}
type Handler<E extends Env = any, P extends string = any> = (c: Context<E, P>) => string;

interface Route<M extends string, P extends string> {
  method: M;
  path: P;
}
interface HandlerInterface<E extends Env, S, BasePath extends string> {
  <P extends string>(path: P, handler: Handler<E, P>): App<E, S & { [K in P]: Route<"get", P> }, BasePath>;
}

class App<E extends Env = Env, S = {}, BasePath extends string = "/"> {
  get!: HandlerInterface<E, S, BasePath>;
  routes: [string, Handler][] = [];
  basePath: string = "/";
  constructor() {
    this.get = (path: string, handler: Handler) => {
      this.routes.push([path, handler]);
      return this as any;
    };
  }
  clone(): App<E, S, BasePath> {
    const next = new App<E, S, BasePath>();
    next.routes = [...this.routes];
    return next;
  }
}

const app = new App();
const built = app
  .get("/", (c) => c.text("salama"))
  .get("/user/:name", (c) => c.text(c.req.param("name")))
  .clone();
for (const [path, handler] of built.routes) {
  const c = new Context(path === "/" ? "/" : "/user/ashoush");
  console.log(path, handler(c), JSON.stringify(c.req.param()));
}
