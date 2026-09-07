interface Reader { read(): unknown; }
const callable = Object.assign((): number => 1, { read: (): number => 42 });
const view: Reader = callable;
console.log(view.read());
callable.read = (): number => 63;
console.log(view.read());
console.log(view === callable);

type Adapted = (() => unknown) & { read: () => number };
const adapted: Adapted = callable;
const adaptedView: Reader = adapted;
console.log(adaptedView.read(), adaptedView === callable, view === adapted, adaptedView === view);
callable.read = (): number => 91;
console.log(view.read(), adaptedView.read());
interface OptionalReader { read?(): unknown; }
const optional: OptionalReader = callable;
console.log(optional.read?.());
const other = Object.assign((): number => 1, { read: (): number => 91 });
const otherView: Reader = other;
console.log(view === otherView, otherView === callable);

interface RestReader { read(a: number, b: number): unknown; }
const restCallable = Object.assign((): number => 0, {
  read: (...values: number[]): number => values.length
});
const restView: RestReader = restCallable;
console.log(restView.read(1, 2));
