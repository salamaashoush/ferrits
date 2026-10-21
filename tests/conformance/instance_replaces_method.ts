// A method the class's own body writes over on `this` is the instance's own
// property from then on, which every lookup finds before the prototype's: a
// call written out, a call through an interface, and the method read as a
// value. Hono's `SmartRouter` settles on one router this way.
interface Router {
  name: string;
  add(path: string, value: number): void;
  match(path: string): number[];
}

class Plain implements Router {
  name = "Plain";
  #routes: [string, number][] = [];
  add(path: string, value: number) {
    this.#routes.push([path, value]);
  }
  match(path: string): number[] {
    return this.#routes.filter(([p]) => p === path).map(([, v]) => v);
  }
}

class Failing implements Router {
  name = "Failing";
  add(path: string, value: number) {
    throw new Error(`no ${path} ${value}`);
  }
  match(path: string): number[] {
    return [path.length];
  }
}

class Smart implements Router {
  name = "Smart";
  calls = 0;
  #routers: Router[];
  #routes?: [string, number][] = [];
  constructor(routers: Router[]) {
    this.#routers = routers;
  }
  add(path: string, value: number) {
    this.#routes!.push([path, value]);
  }
  match(path: string): number[] {
    this.calls++;
    const routes = this.#routes!;
    let res: number[] = [];
    let i = 0;
    for (; i < this.#routers.length; i++) {
      const router = this.#routers[i]!;
      try {
        for (const [p, v] of routes) router.add(p, v);
        res = router.match(path);
      } catch {
        continue;
      }
      this.match = router.match.bind(router);
      this.#routers = [router];
      this.#routes = undefined;
      break;
    }
    this.name = `Smart + ${this.#routers[0]!.name}`;
    return res;
  }
}

const smart = new Smart([new Failing(), new Plain()]);
smart.add("/a", 1);
smart.add("/a", 2);
smart.add("/b", 3);
console.log(smart.match("/a"), smart.calls, smart.name);
console.log(smart.match("/b"), smart.calls);
const viewed: Router = smart;
console.log(viewed.match("/a"), smart.calls);
const held = smart.match;
console.log(held("/b"), smart.calls);

// Bound to itself before any replacement, the value is the prototype's and
// calling it does not ask the instance again.
class Counter {
  hits = 0;
  constructor() {
    this.tick = this.tick.bind(this);
  }
  tick(): number {
    return ++this.hits;
  }
}
const counter = new Counter();
const tick = counter.tick;
console.log(counter.tick(), tick(), counter.hits);
