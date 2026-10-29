// The shapes a router's sub-application takes: a generic method a subclass
// inherits, called on the subclass's instance; a field holding one of two
// handler signatures, called through whichever it holds; a marker property
// set on a handler through `as any`; `[x].flat()` over `string | string[]`;
// and a generic function first reached from inside a generic method's body.
const MARK = "__wrapped";
type Plain = (path: string) => string;
type Async = (path: string, tag: string) => Promise<string>;
interface Route { method: string; path: string; handler: Plain | Async }

function wrap<T>(inner: T): T[] {
  return [inner];
}

class Base<P extends string> {
  routes: Route[] = [];
  prefix: string = "";
  add(method: string | string[], path: string | string[], handler: Plain | Async): this {
    for (const p of [path].flat()) {
      for (const m of [method].flat()) this.routes.push({ method: m.toUpperCase(), path: this.prefix + p, handler });
    }
    return this;
  }
  mount<S extends string>(path: S, other: Base<string>): Base<S> {
    const sub = new Base<S>();
    sub.prefix = this.prefix + path;
    for (const r of other.routes) {
      let handler;
      if (r.path.length > 99) {
        handler = r.handler;
      } else {
        handler = async (p: string, tag: string) => "[" + (await r.handler(p, tag)) + "]";
        (handler as any)[MARK] = r.handler;
      }
      sub.routes.push({ method: r.method, path: sub.prefix + r.path, handler });
    }
    console.log("wrapped", wrap(sub.prefix).length);
    return sub;
  }
}
class App extends Base<"/"> {}

const api = new App().add(["get", "put"], ["/x", "/y"], (p: string) => "plain " + p).add("post", "/z", async (p, tag) => tag + " " + p);
const mounted = new App().mount("/api", api);
for (const r of mounted.routes) {
  console.log(r.method, r.path, await r.handler(r.path, "salama"), typeof (r.handler as any)[MARK]);
}
export {};
