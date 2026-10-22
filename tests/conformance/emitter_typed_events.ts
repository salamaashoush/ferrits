// An emitter in `@types/node`'s shape: the events declared as a map from name
// to argument tuple, a generic method answering `this`, and the arguments
// handed on with `apply` as the tuple they arrived as.
type DefaultEventMap = [never];
type EventMap<T> = Record<keyof T, any[]> | DefaultEventMap;
type Key<K, T> = T extends DefaultEventMap ? string | symbol : K | keyof T;
type Args<K, T> = T extends DefaultEventMap ? any[] : K extends keyof T ? T[K] : never;
type Listener<K, T, F> = T extends DefaultEventMap
  ? F
  : K extends keyof T
    ? T[K] extends unknown[]
      ? (...args: T[K]) => void
      : never
    : never;

class Emitter<T extends EventMap<T> = DefaultEventMap> {
  private events = new Map<string | symbol, Function[]>();
  on<K>(name: Key<K, T>, fn: Listener<K, T, (...args: any[]) => void>): this {
    const list = this.events.get(name as string);
    if (list === undefined) this.events.set(name as string, [fn]);
    else list.push(fn);
    return this;
  }
  emit<K>(name: Key<K, T>, ...args: Args<K, T>): boolean {
    const list = this.events.get(name as string);
    if (list === undefined) return false;
    for (const fn of list.slice()) fn.apply(this, args);
    return true;
  }
}

class Source extends Emitter<{ data: [Uint8Array, number]; end: [] }> {}
const s = new Source();
s.on("data", (chunk, at) => console.log("data", chunk.length, at))
  .on("end", () => console.log("end"));
console.log(s.emit("data", new Uint8Array(3), 7));
console.log(s.emit("end"));

// A method in a literal takes the `this` its contextual signature declares,
// which is how `new Readable({ read() { this.push(c) } })` is written.
interface Options {
  read(this: Sink, n: number): void;
}
class Sink {
  pushed: number[] = [];
  options: Options;
  constructor(options: Options) {
    this.options = options;
  }
  push(n: number): void {
    this.pushed.push(n);
  }
  pull(n: number): void {
    this.options.read.call(this, n);
  }
}
const sink = new Sink({
  read(n) {
    for (let i = 0; i < n; i++) this.push(i * 10);
  },
});
sink.pull(3);
console.log(sink.pushed);
