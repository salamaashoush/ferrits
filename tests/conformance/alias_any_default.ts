// A generic alias whose `any` default stands for its constraint is one type
// whether it is written or inferred: `Handler` written bare in a field and
// inferred into a constructor's type argument hold the same function type.
type Env = { Bindings?: object; Variables?: object };
class Context<E extends Env = any, P extends string = any> {
  e?: E;
  p?: P;
  text(s: string): string {
    return `text:${s}`;
  }
}
type Reply = string | Promise<string>;
type Handler<E extends Env = any, P extends string = any, R extends Reply = any> = (c: Context<E, P>) => R;
type Middleware<E extends Env = any, P extends string = string> = (c: Context<E, P>) => Promise<string | void>;
type H<E extends Env = any> = Handler<E> | Middleware<E>;

interface Router<T> {
  name: string;
  add(path: string, handler: T): void;
  all(): T[];
}
class Smart<T> implements Router<T> {
  name = "smart";
  #routers: Router<T>[];
  constructor(init: { routers: Router<T>[] }) {
    this.#routers = init.routers;
  }
  add(path: string, handler: T): void {
    for (const r of this.#routers) r.add(path, handler);
  }
  all(): T[] {
    return this.#routers.flatMap((r) => r.all());
  }
}
class Plain<T> implements Router<T> {
  name = "plain";
  seen: T[] = [];
  add(_path: string, handler: T): void {
    this.seen.push(handler);
  }
  all(): T[] {
    return this.seen;
  }
}
class App<E extends Env = Env> {
  router: Router<[H, string]>;
  constructor(options: { router?: Router<[H<E>, string]> } = {}) {
    this.router = options.router ?? new Smart({ routers: [new Plain()] });
  }
}

const app = new App();
app.router.add("/", [(c: Context) => c.text("salama"), "root"]);
app.router.add("/m", [async (c: Context) => c.text("ashoush"), "mid"]);
for (const [handler, label] of app.router.all()) {
  const out = handler(new Context());
  console.log(app.router.name, label, typeof out === "string" ? out : "promise");
}
