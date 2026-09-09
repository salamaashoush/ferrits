// Generic return adapters, witnesses, and described boxes form one cycle.
// Live allocator bytes must stay constant as the iteration count grows.
interface Box<T> { value: T }
function make(): any {
  return (thunk: () => unknown) => ({ value: thunk() });
}
const sync: <T>(thunk: () => T) => Box<T> = make();
function cycle(): unknown {
  const box = sync(() => (n: number) => n);
  box.value = n => n ? box.value(n - 1) + 1 : 0;
  return box;
}
interface Callable { call: (n: number) => number }
class CallableItem {
  text: string;
  call: (n: number) => number = n => n;
  constructor(text: string) { this.text = text; }
}
let sink = 0;
function classCycle(i: number): unknown {
  const item = new CallableItem("owned-" + i);
  const view: Callable = item;
  view.call = n => n ? view.call(n - 1) + item.text.length : 0;
  sink += view.call(2);
  return view;
}
type DynamicView = { key: string };
function dynamicCycle(i: number): void {
  const fn = () => i;
  const view = fn as any as DynamicView;
  view.key = "dynamic-" + i;
  (view as any).self = view;
  (view as any).callback = () => view.key;
  const read = (view as any).callback as () => string;
  sink += read().length;
}
const turns = Number(process.argv[2] ?? "500");
for (let i = 0; i < turns; i++) { cycle(); classCycle(i); dynamicCycle(i); }
console.log(sink);
