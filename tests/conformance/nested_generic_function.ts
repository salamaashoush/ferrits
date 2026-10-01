// A generic function declared inside a body is typed per set of type
// arguments its calls give it, and each call answers its own instance's
// result rather than the bound its declaration names.

interface View { a: number }
interface Client {
  view(name: string): Promise<View>;
  label(name: string): Promise<string>;
}

function make(prefix: string): Client {
  let calls = 0;
  async function again<T>(name: string, ask: () => Promise<T>): Promise<T> {
    calls++;
    return await ask();
  }
  async function view(n: string): Promise<View> {
    return { a: n.length + prefix.length };
  }
  return {
    view: (name) => again(name, () => view(name)),
    label: (name) => again(name, async () => `${prefix}:${name}:${calls}`),
  };
}

function pairUp(xs: number[]): string[] {
  function each<A, B>(items: A[], f: (a: A) => B): B[] {
    const out: B[] = [];
    for (const x of items) out.push(f(x));
    return out;
  }
  const doubled = each(xs, (x) => x * 2);
  return each(doubled, (n) => `#${n}`);
}

function depth(n: number): number {
  function down<T>(v: T, k: number): T {
    return k <= 0 ? v : down(v, k - 1);
  }
  return down(n, 3) + down("ab", 2).length;
}

async function main() {
  const c = make("p");
  const v = await c.view("abc");
  console.log(v.a, await c.label("x"));
  console.log(pairUp([1, 2, 3]), depth(5));
}
main();
