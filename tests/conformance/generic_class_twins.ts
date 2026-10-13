// One generic class at two sets of type arguments that lay out the same is
// one object under either name: a handler written for `Context` is handed a
// `Context<{}, "/user/:id", I>`, and a write through one name is read
// through the other.
type Input = { in?: {}; out?: {} };
class Req<P extends string = string, O = {}> {
  path: string;
  routeIndex = 0;
  constructor(path: string) {
    this.path = path;
  }
  param(): P {
    return this.path as P;
  }
  valid(): O | undefined {
    return undefined;
  }
}
class Context<E extends { name?: string } = {}, P extends string = string, I extends Input = {}> {
  req: Req<P, I["out"]>;
  status = 200;
  env: string;
  seen: string[] = [];
  constructor(req: Req<P, I["out"]>, env: string) {
    this.req = req;
    this.env = env;
  }
  text(body: string): string {
    this.seen.push(body);
    return `${this.status} ${body} ${this.req.param()}`;
  }
}
type Handler<E extends { name?: string } = {}, P extends string = string, I extends Input = {}> = (c: Context<E, P, I>) => string;

function run<P extends string, I extends Input>(path: P, handler: Handler<{}, P, I>): string {
  const context = new Context<{}, P, I>(new Req<P, I["out"]>(path), "env");
  return handler(context);
}

const plain: Handler = (c) => c.text("plain");
const typed: Handler<{}, "/user/:id", { out: { id: string } }> = (c) => c.text(c.req.param().length.toString());
console.log(run("/a", plain));
console.log(run("/user/:id", typed));

function describe(c: Context): string {
  c.status = 404;
  return c.text("described") + " " + c.seen.length;
}
const specific = new Context<{}, "/x", { out: { n: number } }>(new Req<"/x", { n: number }>("/x"), "e");
console.log(describe(specific), specific.status, specific.seen.join(","));

interface Options {
  detail?: any;
  code?: any;
  status?: number;
}
function report(options: Options = {}): string {
  return `${options.status ?? 500} ${String(options.detail)} ${String(options.code)}`;
}
console.log(report(), report({ status: 404, detail: "missing" }));
