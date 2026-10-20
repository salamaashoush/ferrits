// A type the check stage hands back is the type infer gave it: `void` raised
// as `undefined` came back as a second `() => Promise<undefined>`, and a
// router holding Hono's handlers, whose `next` is `() => Promise<void>`,
// was two unions of them no slot could be both of.
type Next = () => Promise<void>;
type Handler = (name: string, next: Next) => Promise<string> | string;
type Route<T> = [T, string][];

class Router<T> {
  routes: Route<T> = [];
  add(handler: T, path: string): void {
    this.routes.push([handler, path]);
  }
  match(path: string): Route<T> {
    return this.routes.filter(([, p]) => p === path);
  }
}

const router = new Router<Handler>();
router.add(async (name, next) => {
  await next();
  return `hello ${name}`;
}, "/a");
router.add((name) => `bye ${name}`, "/b");
const found: [Handler, string][] = router.match("/a");
for (const [h] of found) {
  console.log(await h("ada", async () => {}));
}
export {};
