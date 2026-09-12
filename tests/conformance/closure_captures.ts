// A captured variable nothing writes after its declaration is copied into
// the closure; one that is written anywhere is shared through a cell. Each
// pair below is one of those, and the chained call at the end is the shape
// whose inner argument the representation pass once never visited, so
// `offset(0.25)(1)` answered 1.
function offset(value: number): (n: number) => number { return (n) => n + value; }
function counter(start: number): () => number { let c = start; return () => ++c; }
function shifting(value: number): [() => number, () => void] { return [() => value, () => { value += 10; }]; }
function laterLet(): () => number { let v = 1; const f = () => v; v = 2; return f; }
function loopClosures(): (() => number)[] { const fs: (() => number)[] = []; for (let i = 0; i < 3; i++) fs.push(() => i); return fs; }
function loopConst(): (() => number)[] { const fs: (() => number)[] = []; for (const x of [4, 5, 6]) fs.push(() => x); return fs; }
function strs(name: string): () => string { return () => name + "!"; }
function assignInner(x: number): number { const f = () => { x = 99; }; f(); return x; }
class Box { v: number; constructor(v: number) { this.v = v; } }
function boxes(b: Box): () => number { return () => b.v; }
const [get, bump] = shifting(1);
bump();
bump();
console.log(offset(0.25)(1), counter(5)(), get(), laterLet()(), loopClosures().map((f) => f()), loopConst().map((f) => f()), strs("a")(), assignInner(1), boxes(new Box(7))());
let outer = 1;
const readOuter = () => outer;
outer = 3;
console.log(readOuter());
const twice = (f: (n: number) => number) => (n: number) => f(f(n));
console.log(twice(offset(0.5))(1), twice((n) => n * 3)(2));
