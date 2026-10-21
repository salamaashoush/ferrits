// `a = b = undefined` is worth `undefined` whatever `b` holds, so a chain of
// stores into places of different types is one value handed along.
class Router {
  middleware: string[] | undefined = ["salama"];
  routes: number | undefined = 1;
  tries: Map<string, number> | undefined = new Map([["ashoush", 2]]);
  release(): void {
    this.middleware = this.routes = this.tries = undefined;
  }
}
const router = new Router();
router.release();
console.log(router.middleware, router.routes, router.tries);
let n: number | null = 1;
let s: string | null = "s";
const both = (s = n = null);
console.log(n, s, both);
