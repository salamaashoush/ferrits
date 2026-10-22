// `node:events`, node's `EventEmitter` and the functions beside it.
//
// TypeScript rather than a table because an emitter is a data structure: a
// list of listeners per name, walked by `emit`. Node's `lib/events.js` is the
// reference, and the order things happen in is its order: `newListener`
// before the listener is added, `removeListener` after it is gone, a `once`
// listener unlinked before it runs, and a walk over a copy of the list so a
// listener added or removed during an emit does not change that emit.
//
// The type parameter is `@types/node`'s: a map from event name to the tuple
// of arguments, `class S extends EventEmitter<{ data: [Uint8Array] }>`, or
// nothing at all, where every name takes any arguments.

type EventMap<T> = Record<keyof T, any[]>;
type IfEventMap<Events extends EventMap<Events>, True, False> = {} extends Events ? False : True;
interface EventEmitterEventMap {
  newListener: [eventName: string | symbol, listener: (...args: any[]) => void];
  removeListener: [eventName: string | symbol, listener: (...args: any[]) => void];
}
type Args<Events extends EventMap<Events>, EventName extends string | symbol> = IfEventMap<
  Events,
  EventName extends keyof Events
    ? Events[EventName]
    : EventName extends keyof EventEmitterEventMap
      ? EventEmitterEventMap[EventName]
      : any[],
  any[]
>;
type EventNames<Events extends EventMap<Events>, EventName extends string | symbol> = IfEventMap<
  Events,
  EventName | (keyof Events & (string | symbol)) | keyof EventEmitterEventMap,
  string | symbol
>;
type Listener<Events extends EventMap<Events>, EventName extends string | symbol> = IfEventMap<
  Events,
  (
    ...args: EventName extends keyof Events
      ? Events[EventName]
      : EventName extends keyof EventEmitterEventMap
        ? EventEmitterEventMap[EventName]
        : any[]
  ) => void,
  (...args: any[]) => void
>;

export interface EventEmitterOptions {
  captureRejections?: boolean | undefined;
}

type Fn = (...args: any[]) => void;

/// One registration: the function the program handed over, and for a `once`
/// the wrapper that unlinks it, which is what `rawListeners` answers.
interface Entry {
  listener: Fn;
  raw: Fn;
}

const kErrorMonitor: unique symbol = Symbol("events.errorMonitor");
const kRejection: unique symbol = Symbol.for("nodejs.rejection");

let defaultMax = 10;
let defaultCapture = false;

/// Node's own message for an argument of the wrong type, which is what a
/// program that reaches past the types with an `any` is told.
function invalidListener(value: unknown): TypeError {
  const shown = typeof value === "number" || typeof value === "boolean" ? ` (${String(value)})` : "";
  const err = new TypeError(
    `The "listener" argument must be of type function. Received type ${typeof value}${shown}`,
  );
  return err;
}

/// Where a name sits in `eventNames`: an array index first, in numeric
/// order, then every other string in the order it was first registered,
/// then the symbols the same way, which is `Reflect.ownKeys` over node's
/// `_events` object.
function indexKey(name: string | symbol): number {
  if (typeof name !== "string") return -1;
  if (name.length === 0 || name.length > 10) return -1;
  if (name !== "0" && name.charCodeAt(0) === 48) return -1;
  for (let i = 0; i < name.length; i++) {
    const c = name.charCodeAt(i);
    if (c < 48 || c > 57) return -1;
  }
  const n = Number(name);
  return n < 4294967295 ? n : -1;
}

export class EventEmitter<T extends EventMap<T> = any> {
  #events: Map<string | symbol, Entry[]> = new Map();
  #max: number | undefined = undefined;
  #warned: Set<string | symbol> = new Set();
  #capture: boolean;

  constructor(options?: EventEmitterOptions) {
    this.#capture = options?.captureRejections ?? defaultCapture;
  }

  static get defaultMaxListeners(): number {
    return defaultMax;
  }
  static set defaultMaxListeners(n: number) {
    if (typeof n !== "number" || n < 0 || Number.isNaN(n)) {
      throw new RangeError(
        `The value of "defaultMaxListeners" is out of range. It must be a non-negative number. Received ${String(n)}`,
      );
    }
    defaultMax = n;
  }

  static get captureRejections(): boolean {
    return defaultCapture;
  }
  static set captureRejections(value: boolean) {
    defaultCapture = value;
  }

  static readonly errorMonitor: typeof kErrorMonitor = kErrorMonitor;
  static readonly captureRejectionSymbol: typeof kRejection = kRejection;
  static readonly usingDomains: boolean = false;

  setMaxListeners(n: number): this {
    if (typeof n !== "number" || n < 0 || Number.isNaN(n)) {
      throw new RangeError(
        `The value of "n" is out of range. It must be a non-negative number. Received ${String(n)}`,
      );
    }
    this.#max = n;
    return this;
  }

  getMaxListeners(): number {
    return this.#max ?? defaultMax;
  }

  #add(name: string | symbol, listener: Fn, raw: Fn, prepend: boolean): void {
    if (typeof listener !== "function") throw invalidListener(listener);
    // Before it is added, so a `newListener` listener that registers for the
    // same name lands ahead of this one.
    if (this.#events.has("newListener")) {
      this.emit("newListener" as EventNames<T, "newListener">, ...([name, listener] as Args<T, "newListener">));
    }
    let list = this.#events.get(name);
    if (list === undefined) {
      list = [];
      this.#events.set(name, list);
    }
    const entry: Entry = { listener, raw };
    if (prepend) list.unshift(entry);
    else list.push(entry);
    const max = this.getMaxListeners();
    if (max > 0 && list.length > max && !this.#warned.has(name)) {
      this.#warned.add(name);
      const what = typeof name === "symbol" ? name.toString() : name;
      process.emitWarning(
        `Possible EventEmitter memory leak detected. ${list.length} ${what} listeners added to [${this.constructor.name}]. MaxListeners is ${max}. Use emitter.setMaxListeners() to increase limit`,
        "MaxListenersExceededWarning",
      );
    }
  }

  #wrap(name: string | symbol, listener: Fn): Fn {
    let fired = false;
    const raw: Fn = (...args: any[]): void => {
      if (fired) return;
      fired = true;
      this.#remove(name, raw);
      listener.apply(this, args);
    };
    return raw;
  }

  #remove(name: string | symbol, listener: Fn): void {
    const list = this.#events.get(name);
    if (list === undefined) return;
    // The last registration of it, which is the one node takes off.
    for (let i = list.length - 1; i >= 0; i--) {
      const entry = list[i]!;
      if (entry.listener !== listener && entry.raw !== listener) continue;
      list.splice(i, 1);
      if (list.length === 0) this.#events.delete(name);
      if (this.#events.has("removeListener")) {
        this.emit(
          "removeListener" as EventNames<T, "removeListener">,
          ...([name, entry.listener] as Args<T, "removeListener">),
        );
      }
      return;
    }
  }

  addListener<E extends string | symbol>(eventName: EventNames<T, E>, listener: Listener<T, E>): this {
    this.#add(eventName, listener as Fn, listener as Fn, false);
    return this;
  }

  on<E extends string | symbol>(eventName: EventNames<T, E>, listener: Listener<T, E>): this {
    this.#add(eventName, listener as Fn, listener as Fn, false);
    return this;
  }

  prependListener<E extends string | symbol>(eventName: EventNames<T, E>, listener: Listener<T, E>): this {
    this.#add(eventName, listener as Fn, listener as Fn, true);
    return this;
  }

  once<E extends string | symbol>(eventName: EventNames<T, E>, listener: Listener<T, E>): this {
    this.#add(eventName, listener as Fn, this.#wrap(eventName, listener as Fn), false);
    return this;
  }

  prependOnceListener<E extends string | symbol>(eventName: EventNames<T, E>, listener: Listener<T, E>): this {
    this.#add(eventName, listener as Fn, this.#wrap(eventName, listener as Fn), true);
    return this;
  }

  off<E extends string | symbol>(eventName: EventNames<T, E>, listener: Listener<T, E>): this {
    this.#remove(eventName, listener as Fn);
    return this;
  }

  removeListener<E extends string | symbol>(eventName: EventNames<T, E>, listener: Listener<T, E>): this {
    this.#remove(eventName, listener as Fn);
    return this;
  }

  removeAllListeners<E extends string | symbol>(eventName?: EventNames<T, E>): this {
    if (!this.#events.has("removeListener")) {
      if (eventName === undefined) this.#events.clear();
      else this.#events.delete(eventName);
      return this;
    }
    // With a `removeListener` listener there, each removal is reported, and
    // `removeListener`'s own go last so they hear every other one.
    if (eventName === undefined) {
      for (const name of this.eventNames()) {
        if (name !== "removeListener") this.removeAllListeners(name as EventNames<T, E>);
      }
      this.removeAllListeners("removeListener" as EventNames<T, E>);
      this.#events.clear();
      return this;
    }
    const list = this.#events.get(eventName);
    if (list === undefined) return this;
    for (let i = list.length - 1; i >= 0; i--) this.#remove(eventName, list[i]!.raw);
    return this;
  }

  emit<E extends string | symbol>(eventName: EventNames<T, E>, ...args: Args<T, E>): boolean {
    const name: string | symbol = eventName;
    if (name === "error") {
      const monitors = this.#events.get(kErrorMonitor);
      if (monitors !== undefined) {
        for (const entry of monitors.slice()) entry.raw.apply(this, args);
      }
      if (!this.#events.has("error")) {
        const er: unknown = args.length > 0 ? args[0] : undefined;
        if (er instanceof Error) throw er;
        const err = new Error(`Unhandled error. (${inspectShort(er)})`);
        throw err;
      }
    }
    const list = this.#events.get(name);
    if (list === undefined) return false;
    for (const entry of list.slice()) {
      const result: unknown = entry.raw.apply(this, args);
      if (this.#capture && result instanceof Promise) {
        result.then(undefined, (reason: unknown) => {
          queueMicrotask(() => this.#rejected(reason, name, args));
        });
      }
    }
    return true;
  }

  #rejected(reason: unknown, name: string | symbol, args: unknown[]): void {
    const own = (this as unknown as Record<symbol, unknown>)[kRejection];
    if (typeof own === "function") {
      (own as Fn).apply(this, [reason, name, ...args]);
      return;
    }
    this.emit("error" as EventNames<T, "error">, ...([reason] as Args<T, "error">));
  }

  listenerCount<E extends string | symbol>(eventName: EventNames<T, E>, listener?: Listener<T, E>): number {
    const list = this.#events.get(eventName);
    if (list === undefined) return 0;
    if (listener === undefined) return list.length;
    let n = 0;
    for (const entry of list) {
      if (entry.listener === (listener as Fn) || entry.raw === (listener as Fn)) n++;
    }
    return n;
  }

  listeners<E extends string | symbol>(eventName: EventNames<T, E>): Listener<T, E>[] {
    const list = this.#events.get(eventName);
    if (list === undefined) return [];
    return list.map((entry) => entry.listener as Listener<T, E>);
  }

  rawListeners<E extends string | symbol>(eventName: EventNames<T, E>): Listener<T, E>[] {
    const list = this.#events.get(eventName);
    if (list === undefined) return [];
    return list.map((entry) => entry.raw as Listener<T, E>);
  }

  eventNames(): (string | symbol)[] {
    const indices: [number, string][] = [];
    const strings: string[] = [];
    const symbols: symbol[] = [];
    for (const name of this.#events.keys()) {
      if (typeof name === "symbol") {
        symbols.push(name);
        continue;
      }
      const at = indexKey(name);
      if (at >= 0) indices.push([at, name]);
      else strings.push(name);
    }
    indices.sort((a, b) => a[0] - b[0]);
    const out: (string | symbol)[] = indices.map((pair) => pair[1]);
    for (const s of strings) out.push(s);
    for (const s of symbols) out.push(s);
    return out;
  }
}

/// What node's `Unhandled error.` message shows of a value that is not an
/// `Error`: `util.inspect` of it.
function inspectShort(value: unknown): string {
  if (typeof value === "string") return `'${value}'`;
  return String(value);
}

export default EventEmitter;

export const errorMonitor: typeof kErrorMonitor = kErrorMonitor;
export const captureRejectionSymbol: typeof kRejection = kRejection;
