// A `new` of a generic class that pins none of its arguments is
// `Ctx<any, any>` to `tsc`, which goes wherever an instance is wanted. Here
// each instance is a class of its own, so the `new` builds the instance its
// value flows into: Hono's dispatch makes its `Context` this way and hands it
// to handlers typed by the app's environment, which write to it.
type Env = { Bindings?: Record<string, unknown>; Variables?: Record<string, unknown> };
type Options<E extends Env> = { env?: E["Bindings"]; path?: string };

class Ctx<E extends Env = any, P extends string = any> {
  path: string;
  env: E["Bindings"] | undefined;
  status = 200;
  constructor(_req: string, options?: Options<E>) {
    this.path = options?.path ?? "/";
    this.env = options?.env;
  }
}

type Handler<E extends Env> = (c: Ctx<E, string>) => string;

class App<E extends Env = Env> {
  handlers: Handler<E>[] = [];
  on(h: Handler<E>): void {
    this.handlers.push(h);
  }
  dispatch(path: string): string {
    const c = new Ctx("req", { path });
    const out = this.handlers.map((h) => h(c)).join(",");
    return `${out} ${c.status}`;
  }
}

const app = new App();
app.on((c) => "got " + c.path);
app.on((c) => {
  c.status = 404;
  return "missing";
});
console.log(app.dispatch("/x"));
