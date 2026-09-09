interface Box<T> { value: T }
let latest: Box<unknown> | undefined;
function make(): any {
  return (thunk: () => unknown) => {
    const box = { value: thunk() };
    latest = box;
    return box;
  };
}
const sync: <T>(thunk: () => T) => Box<T> = make();
const box = sync(() => (n: number) => n + 1);
console.log(box.value(41));
const detached = box.value;
console.log(detached(9));
box.value = n => n + 2;
console.log(box.value(40), detached(40));
console.log((latest!.value as (n: number) => number)(40));

type MaybeFunction = ((n: number) => number) | undefined;
function invoke(box: Box<MaybeFunction>): number | undefined {
  return box.value?.(10);
}
const optional = sync<MaybeFunction>(() => undefined);
console.log(invoke(optional));
optional.value = n => n + 5;
console.log(invoke(optional));
optional.value = undefined;
console.log(invoke(optional));

box["value"] = n => n + 3;
console.log(box["value"](39));
let selected = box;
const other = sync(() => (n: number) => n + 100);
selected[(selected = other, "value")] = n => n + 4;
console.log(box.value(38), other.value(1));

interface Options { name: string; callback?: () => number }
function read(options: Options) {
  console.log(options.name, options.callback?.());
}
const missing = { name: "missing" };
const present = { name: "present", callback: () => 42 };
read(missing);
read(present);

function cycle(): void {
  const box = sync(() => (n: number) => n);
  box.value = n => n ? box.value(n - 1) + 1 : 0;
  console.log(box.value(4));
}
cycle();

// Boxing this view must retain its receiver's descriptor. The receiver was
// allocated under an interchangeable generic layout; collection and release
// must use that allocation's header consistently.
const exposed: unknown = box;
console.log(typeof exposed);
