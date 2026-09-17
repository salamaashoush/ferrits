function* range(a: number, b: number, step = 1): Generator<number> { for (let i = a; i < b; i += step) yield i; }
console.log([...range(0, 3)], [...range(0, 6, 2)]);
async function greet(name = "world", times = 2): Promise<string> { return ("hi " + name + " ").repeat(times).trim(); }
greet().then((s) => console.log(s));
greet("there", 1).then((s) => console.log(s));
class Svc {
  async load(id = 7, tag = "t"): Promise<string> { return tag + id; }
  *steps(n = 2): Generator<number> { for (let i = 0; i < n; i++) yield i; }
}
const svc = new Svc();
svc.load().then((s) => console.log(s));
console.log([...svc.steps()], [...svc.steps(3)]);
