// `node:events`, node's `EventEmitter` and the functions beside it.
//
// TypeScript rather than a table because an emitter is a data structure: a
// list of listeners per name, walked by `emit`. Node's `lib/events.js` is the
// reference, and the order things happen in is its order: `newListener`
// before the listener is added, `removeListener` after it is gone, a `once`
// listener unlinked before it runs, and a listener added or removed during an
// emit not changing that emit. That last is copy-on-write here: adding or
// removing replaces a name's list, so an emit walks the one it read without
// copying it, and nothing is allocated per emit.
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

/// A name's listeners, held at the type its events carry: `Slot<[number]>`
/// for a `data: [number]`, `Slot<any[]>` for an emitter with no event map.
/// The list is replaced rather than written, so an emit walks the one it
/// read. What every operation but a typed emit reads goes through here.
abstract class SlotBase {
  abstract size(): number;
  abstract raw(i: number): Fn;
  abstract origin(i: number): Fn;
  abstract addUntyped(raw: Fn, origin: Fn, prepend: boolean): void;
  abstract without(i: number): void;
  abstract find(listener: Fn): number;
  abstract applyAll(self: unknown, args: unknown[]): void;

  rawList(): Fn[] {
    const out: Fn[] = [];
    for (let i = 0; i < this.size(); i++) out.push(this.raw(i));
    return out;
  }

  originList(): Fn[] {
    const out: Fn[] = [];
    for (let i = 0; i < this.size(); i++) out.push(this.origin(i));
    return out;
  }
}

class Slot<A extends unknown[]> extends SlotBase {
  fns: ((...args: A) => void)[] = [];
  // Beside each listener the one it was registered as, which `listeners`
  // answers and `off` is handed. A `once` stands in `fns` as its wrapper,
  // and until the first one each listener is its own, so there is nothing to
  // keep. At the slot's type, like `fns`, because a cast to `Fn` is an
  // adapter and a comparison needs none.
  owns: ((...args: A) => void)[] | undefined = undefined;

  size(): number {
    return this.fns.length;
  }

  raw(i: number): Fn {
    return this.fns[i]! as Fn;
  }

  origin(i: number): Fn {
    return (this.owns === undefined ? this.fns[i]! : this.owns[i]!) as Fn;
  }

  /// One registered as itself, which is every listener but a `once`.
  addOwn(fn: (...args: A) => void, prepend: boolean): void {
    if (this.owns !== undefined) this.owns = prepend ? [fn, ...this.owns] : [...this.owns, fn];
    this.fns = prepend ? [fn, ...this.fns] : [...this.fns, fn];
  }

  /// A `once`, which is called as its wrapper and found by what it wraps.
  addOnce(wrapper: (...args: A) => void, origin: (...args: A) => void, prepend: boolean): void {
    const owns = this.owns ?? this.fns;
    this.owns = prepend ? [origin, ...owns] : [...owns, origin];
    this.fns = prepend ? [wrapper, ...this.fns] : [...this.fns, wrapper];
  }

  /// One registered at a type this slot was not made at, which a name
  /// reached through a wider type adds: held here at this slot's type, so
  /// it is called with the arguments each emit of the name passes.
  addUntyped(raw: Fn, origin: Fn, prepend: boolean): void {
    if (raw === origin) this.addOwn(raw as (...args: A) => void, prepend);
    else this.addOnce(raw as (...args: A) => void, origin as (...args: A) => void, prepend);
  }

  without(i: number): void {
    this.fns = this.fns.filter((_, j) => j !== i);
    if (this.owns !== undefined) this.owns = this.owns.filter((_, j) => j !== i);
  }

  /// The last registration of a listener, by itself or by the `once` it was
  /// wrapped in, which is the one node takes off.
  find(listener: Fn): number {
    const fns = this.fns;
    const owns = this.owns;
    for (let i = fns.length - 1; i >= 0; i--) {
      if (fns[i] === listener || (owns !== undefined && owns[i] === listener)) return i;
    }
    return -1;
  }

  /// The same, for a listener at this slot's own type, which `off` is handed.
  findTyped(listener: (...args: A) => void): number {
    const fns = this.fns;
    const owns = this.owns;
    for (let i = fns.length - 1; i >= 0; i--) {
      if (fns[i] === listener || (owns !== undefined && owns[i] === listener)) return i;
    }
    return -1;
  }

  applyAll(self: unknown, args: unknown[]): void {
    const fns = this.fns;
    for (let i = 0; i < fns.length; i++) (fns[i]! as Fn).apply(self, args);
  }
}

/// A slot at the type `A`, or `undefined` for one made at another, which a
/// name reached through a wider type finds (`emit(name as string)`, or
/// `events.once` over a typed emitter). The assertion saying so is the only
/// throw here.
function typedSlot<A extends unknown[]>(base: SlotBase): Slot<A> | undefined {
  try {
    return base as Slot<A>;
  } catch {
    return undefined;
  }
}

export class EventEmitter<T extends EventMap<T> = any> {
  // One slot per name, holding the listeners at the type the name's events
  // carry, so an emit calls each with its own arguments and builds nothing.
  #slots: Map<string | symbol, SlotBase> = new Map();
  #max: number | undefined = undefined;
  #warned: Set<string | symbol> = new Set();
  #capture: boolean;
  // Whether an `errorMonitor` listener has ever been added, which is what
  // makes an `emit` ask whether it is emitting an `error`.
  #monitored = false;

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

  // The module's functions themselves, as node's are: `EventEmitter.once ===
  // once`.
  static readonly once: typeof once = once;
  static readonly on: typeof on = on;
  static readonly getEventListeners: typeof getEventListeners = getEventListeners;
  static readonly getMaxListeners: typeof getMaxListeners = getMaxListeners;
  static readonly setMaxListeners: typeof setMaxListeners = setMaxListeners;
  static readonly listenerCount: typeof listenerCount = listenerCount;
  static readonly addAbortListener: typeof addAbortListener = addAbortListener;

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

  #add<E extends string | symbol>(name: string | symbol, listener: Listener<T, E>, once: boolean, prepend: boolean): void {
    if (typeof listener !== "function") throw invalidListener(listener);
    // Before it is added, so a `newListener` listener that registers for the
    // same name lands ahead of this one.
    if (this.#slots.has("newListener")) {
      const added = listener as Fn;
      this.emit<"newListener">("newListener" as EventNames<T, "newListener">, ...([name, added] as Args<T, "newListener">));
    }
    if (name === kErrorMonitor) this.#monitored = true;
    const typed = listener as (...a: Args<T, E>) => void;
    let base = this.#slots.get(name);
    if (base === undefined) {
      base = new Slot<Args<T, E>>();
      this.#slots.set(name, base);
    }
    const slot = typedSlot<Args<T, E>>(base);
    // As `Fn` only where it has to be one: a cast to it is an adapter.
    if (slot === undefined) {
      const origin = listener as Fn;
      base.addUntyped(once ? this.#wrapUntyped(name, origin) : origin, origin, prepend);
    } else if (once) {
      slot.addOnce(this.#wrap<E>(name, typed), typed, prepend);
    } else {
      slot.addOwn(typed, prepend);
    }
    const length = base.size();
    const max = this.getMaxListeners();
    if (max > 0 && length > max && !this.#warned.has(name)) {
      this.#warned.add(name);
      const what = typeof name === "symbol" ? name.toString() : name;
      process.emitWarning(
        `Possible EventEmitter memory leak detected. ${length} ${what} listeners added to [${this.constructor.name}]. MaxListeners is ${max}. Use emitter.setMaxListeners() to increase limit`,
        "MaxListenersExceededWarning",
      );
    }
  }

  /// A `once`: unlinked before it runs, by the listener it was registered
  /// as, which is what `off` would be handed.
  #wrap<E extends string | symbol>(name: string | symbol, listener: (...a: Args<T, E>) => void): (...a: Args<T, E>) => void {
    let fired = false;
    return (...args: Args<T, E>): void => {
      if (fired) return;
      fired = true;
      this.#removeTyped<E>(name, listener);
      listener.apply(this, args);
    };
  }

  #wrapUntyped(name: string | symbol, origin: Fn): Fn {
    let fired = false;
    return (...args: any[]): void => {
      if (fired) return;
      fired = true;
      this.#remove(name, origin);
      origin.apply(this, args);
    };
  }

  #remove(name: string | symbol, listener: Fn): void {
    const slot = this.#slots.get(name);
    if (slot === undefined) return;
    this.#removeAt(name, slot, slot.find(listener));
  }

  /// `off` with the listener at its name's own type, found without making
  /// the adapter a cast to `Fn` would.
  #removeTyped<E extends string | symbol>(name: string | symbol, listener: (...a: Args<T, E>) => void): void {
    const base = this.#slots.get(name);
    if (base === undefined) return;
    const slot = typedSlot<Args<T, E>>(base);
    const i = slot !== undefined ? slot.findTyped(listener) : base.find(listener as Fn);
    this.#removeAt(name, base, i);
  }

  #removeAt(name: string | symbol, slot: SlotBase, i: number): void {
    if (i < 0) return;
    // Asked again once it is gone, as node does: taking the last
    // `removeListener` listener off reports nothing, and one still there
    // after was there before.
    const removed: Fn | undefined = this.#slots.has("removeListener") ? slot.origin(i) : undefined;
    if (slot.size() === 1) this.#slots.delete(name);
    else slot.without(i);
    if (this.#slots.has("removeListener")) {
      this.emit<"removeListener">(
        "removeListener" as EventNames<T, "removeListener">,
        ...([name, removed!] as Args<T, "removeListener">),
      );
    }
  }

  addListener<E extends string | symbol>(eventName: EventNames<T, E>, listener: Listener<T, E>): this {
    this.#add<E>(eventName, listener, false, false);
    return this;
  }

  on<E extends string | symbol>(eventName: EventNames<T, E>, listener: Listener<T, E>): this {
    this.#add<E>(eventName, listener, false, false);
    return this;
  }

  prependListener<E extends string | symbol>(eventName: EventNames<T, E>, listener: Listener<T, E>): this {
    this.#add<E>(eventName, listener, false, true);
    return this;
  }

  once<E extends string | symbol>(eventName: EventNames<T, E>, listener: Listener<T, E>): this {
    this.#add<E>(eventName, listener, true, false);
    return this;
  }

  prependOnceListener<E extends string | symbol>(eventName: EventNames<T, E>, listener: Listener<T, E>): this {
    this.#add<E>(eventName, listener, true, true);
    return this;
  }

  off<E extends string | symbol>(eventName: EventNames<T, E>, listener: Listener<T, E>): this {
    this.#removeTyped<E>(eventName, listener as (...a: Args<T, E>) => void);
    return this;
  }

  removeListener<E extends string | symbol>(eventName: EventNames<T, E>, listener: Listener<T, E>): this {
    this.#removeTyped<E>(eventName, listener as (...a: Args<T, E>) => void);
    return this;
  }

  removeAllListeners<E extends string | symbol>(eventName?: EventNames<T, E>): this {
    if (!this.#slots.has("removeListener")) {
      if (eventName === undefined) this.#slots.clear();
      else this.#slots.delete(eventName);
      return this;
    }
    // With a `removeListener` listener there, each removal is reported, and
    // `removeListener`'s own go last so they hear every other one.
    if (eventName === undefined) {
      for (const name of this.eventNames()) {
        if (name !== "removeListener") this.removeAllListeners(name as EventNames<T, E>);
      }
      this.removeAllListeners("removeListener" as EventNames<T, E>);
      this.#slots.clear();
      return this;
    }
    const slot = this.#slots.get(eventName);
    if (slot === undefined) return this;
    for (let i = slot.size() - 1; i >= 0; i--) this.#remove(eventName, slot.raw(i));
    return this;
  }

  emit<E extends string | symbol>(eventName: EventNames<T, E>, ...args: Args<T, E>): boolean {
    const name: string | symbol = eventName;
    const base = this.#slots.get(name);
    // An `error` is special only where nothing listens for it or something
    // monitors it, so the name is compared in those two cases alone.
    if (base === undefined) {
      if (name === "error") this.#erroring(base, args);
      return false;
    }
    if (this.#monitored && name === "error") this.#erroring(base, args);
    if (this.#capture) {
      this.#capturing(base, name, args);
      return true;
    }
    const slot = typedSlot<Args<T, E>>(base);
    if (slot !== undefined) {
      const fns = slot.fns;
      for (let i = 0; i < fns.length; i++) fns[i]!.apply(this, args);
      return true;
    }
    base.applyAll(this, args);
    return true;
  }

  /// `errorMonitor` hears an `error` first, and one nothing listens for is
  /// thrown.
  #erroring(slot: SlotBase | undefined, args: unknown[]): void {
    const monitors = this.#slots.get(kErrorMonitor);
    if (monitors !== undefined) monitors.applyAll(this, args);
    if (slot !== undefined) return;
    const er: unknown = args.length > 0 ? args[0] : undefined;
    if (er instanceof Error) throw er;
    throw new Error(`Unhandled error. (${inspectShort(er)})`);
  }

  /// The walk under `captureRejections`, the only one that looks at what a
  /// listener answers.
  #capturing(slot: SlotBase, name: string | symbol, args: unknown[]): void {
    // The arguments outlive the emit only here, where a rejection reports
    // them later, so this is the one place they are copied.
    const kept = args.slice();
    const list = slot.rawList();
    for (let i = 0; i < list.length; i++) {
      const result: unknown = (list[i]! as (...a: unknown[]) => unknown).apply(this, kept);
      if (result instanceof Promise) {
        result.then(undefined, (reason: unknown) => {
          queueMicrotask(() => this.#rejected(reason, name, kept));
        });
      }
    }
  }

  #rejected(reason: unknown, name: string | symbol, args: unknown[]): void {
    const own = (this as unknown as Record<symbol, unknown>)[kRejection];
    if (typeof own === "function") {
      (own as Fn).apply(this, [reason, name, ...args]);
      return;
    }
    this.emit<"error">("error" as EventNames<T, "error">, ...([reason] as Args<T, "error">));
  }

  listenerCount<E extends string | symbol>(eventName: EventNames<T, E>, listener?: Listener<T, E>): number {
    const slot = this.#slots.get(eventName);
    if (slot === undefined) return 0;
    if (listener === undefined) return slot.size();
    let n = 0;
    for (let i = 0; i < slot.size(); i++) {
      if (slot.origin(i) === (listener as Fn) || slot.raw(i) === (listener as Fn)) n++;
    }
    return n;
  }

  listeners<E extends string | symbol>(eventName: EventNames<T, E>): Listener<T, E>[] {
    const slot = this.#slots.get(eventName);
    if (slot === undefined) return [];
    return slot.originList().map((f) => f as Listener<T, E>);
  }

  rawListeners<E extends string | symbol>(eventName: EventNames<T, E>): Listener<T, E>[] {
    const slot = this.#slots.get(eventName);
    if (slot === undefined) return [];
    return slot.rawList().map((f) => f as Listener<T, E>);
  }

  eventNames(): (string | symbol)[] {
    const indices: [number, string][] = [];
    const strings: string[] = [];
    const symbols: symbol[] = [];
    for (const name of this.#slots.keys()) {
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

// What the module object holds under these names when it is loaded. node's
// named exports of a builtin are taken then, so `EventEmitter.defaultMaxListeners
// = 20` changes the class's and leaves these.
export const defaultMaxListeners: number = 10;
export const captureRejections: boolean = false;
export const usingDomains: boolean = false;

/// Node's `AbortError`, which is what an aborted `once` or `on` rejects
/// with: not the signal's reason, which it carries as its `cause`.
class AbortError extends Error {
  readonly code: string = "ABORT_ERR";
  constructor(cause: unknown) {
    super("The operation was aborted", { cause });
    this.name = "AbortError";
  }
}

export interface Abortable {
  signal?: AbortSignal | undefined;
}

/// The first time `eventName` is emitted, as the arguments it was emitted
/// with. An `error` first rejects, unless `error` is what was asked for.
export function once(emitter: EventEmitter, eventName: string | symbol, options?: Abortable): Promise<any[]> {
  return new Promise<any[]>((resolve, reject) => {
    const signal = options?.signal;
    if (signal !== undefined && signal.aborted) {
      reject(new AbortError(signal.reason));
      return;
    }
    const onAbort = (): void => {
      emitter.removeListener(eventName, resolver);
      emitter.removeListener("error", errorListener);
      reject(new AbortError(signal?.reason));
    };
    const resolver = (...args: any[]): void => {
      if (eventName !== "error") emitter.removeListener("error", errorListener);
      signal?.removeEventListener("abort", onAbort);
      resolve(args);
    };
    const errorListener = (err: unknown): void => {
      emitter.removeListener(eventName, resolver);
      signal?.removeEventListener("abort", onAbort);
      reject(err);
    };
    emitter.once(eventName, resolver);
    if (eventName !== "error") emitter.once("error", errorListener);
    signal?.addEventListener("abort", onAbort, { once: true });
  });
}

export interface OnOptions extends Abortable {
  close?: readonly string[] | undefined;
}

/// Every emit of `eventName` from the call on, as an async iterator of the
/// arguments. Listening starts here rather than at the first `next`, so an
/// emit before the loop begins is not lost, which is node's order.
export class EventIterator implements AsyncIterableIterator<any[]> {
  #emitter: EventEmitter;
  #name: string | symbol;
  #queue: any[][] = [];
  #waiting: ((r: IteratorResult<any[]>) => void)[] = [];
  #failing: ((e: unknown) => void)[] = [];
  #error: unknown = undefined;
  #failed = false;
  #done = false;
  #signal: AbortSignal | undefined;
  #onAbort: () => void;
  #onEvent: (...args: any[]) => void;
  #onError: (err: unknown) => void;
  #onClose: () => void;
  #close: readonly string[];

  constructor(emitter: EventEmitter, name: string | symbol, options?: OnOptions) {
    this.#emitter = emitter;
    this.#name = name;
    this.#signal = options?.signal;
    this.#close = options?.close ?? [];
    this.#onEvent = (...args: any[]): void => {
      const next = this.#waiting.shift();
      this.#failing.shift();
      if (next !== undefined) next({ value: args, done: false });
      else this.#queue.push(args);
    };
    this.#onError = (err: unknown): void => this.#fail(err);
    this.#onAbort = (): void => this.#fail(new AbortError(this.#signal?.reason));
    this.#onClose = (): void => this.#finish();
    emitter.on(name, this.#onEvent);
    if (name !== "error") emitter.on("error", this.#onError);
    for (const c of this.#close) emitter.on(c, this.#onClose);
    if (this.#signal !== undefined) {
      if (this.#signal.aborted) this.#fail(new AbortError(this.#signal.reason));
      else this.#signal.addEventListener("abort", this.#onAbort, { once: true });
    }
  }

  #unlisten(): void {
    this.#emitter.removeListener(this.#name, this.#onEvent);
    this.#emitter.removeListener("error", this.#onError);
    for (const c of this.#close) this.#emitter.removeListener(c, this.#onClose);
    this.#signal?.removeEventListener("abort", this.#onAbort);
  }

  #fail(err: unknown): void {
    this.#unlisten();
    const reject = this.#failing.shift();
    this.#waiting.shift();
    if (reject !== undefined) {
      reject(err);
      this.#done = true;
      for (const w of this.#waiting) w({ value: undefined, done: true });
      this.#waiting = [];
      this.#failing = [];
      return;
    }
    this.#error = err;
    this.#failed = true;
  }

  #finish(): void {
    this.#unlisten();
    this.#done = true;
    for (const w of this.#waiting) w({ value: undefined, done: true });
    this.#waiting = [];
    this.#failing = [];
  }

  next(): Promise<IteratorResult<any[]>> {
    const queued = this.#queue.shift();
    if (queued !== undefined) return Promise.resolve({ value: queued, done: false });
    if (this.#failed) {
      this.#failed = false;
      this.#done = true;
      const err = this.#error;
      this.#error = undefined;
      return Promise.reject(err);
    }
    if (this.#done) return Promise.resolve({ value: undefined, done: true });
    return new Promise<IteratorResult<any[]>>((resolve, reject) => {
      this.#waiting.push(resolve);
      this.#failing.push(reject);
    });
  }

  return(): Promise<IteratorResult<any[]>> {
    this.#finish();
    return Promise.resolve({ value: undefined, done: true });
  }

  throw(err: unknown): Promise<IteratorResult<any[]>> {
    this.#unlisten();
    this.#done = true;
    return Promise.reject(err);
  }

  [Symbol.asyncIterator](): EventIterator {
    return this;
  }
}

export function on(emitter: EventEmitter, eventName: string | symbol, options?: OnOptions): EventIterator {
  return new EventIterator(emitter, eventName, options);
}

export function getEventListeners(emitter: EventEmitter, name: string | symbol): ((...args: any[]) => void)[] {
  return emitter.listeners(name);
}

export function getMaxListeners(emitter: EventEmitter): number {
  return emitter.getMaxListeners();
}

export function setMaxListeners(n: number, ...eventTargets: readonly EventEmitter[]): void {
  if (eventTargets.length === 0) {
    EventEmitter.defaultMaxListeners = n;
    return;
  }
  for (const t of eventTargets) t.setMaxListeners(n);
}

/// Deprecated in node, and still there: `emitter.listenerCount(name)`.
export function listenerCount(emitter: EventEmitter, eventName: string | symbol): number {
  return emitter.listenerCount(eventName);
}

/// What `addAbortListener` answers: disposing it takes the listener off.
export class AbortListenerDisposable implements Disposable {
  #signal: AbortSignal;
  #listener: (event: Event) => void;
  constructor(signal: AbortSignal, listener: (event: Event) => void) {
    this.#signal = signal;
    this.#listener = listener;
  }
  [Symbol.dispose](): void {
    this.#signal.removeEventListener("abort", this.#listener);
  }
}

/// Listens for `abort` once, and answers what takes the listener off again.
export function addAbortListener(signal: AbortSignal, listener: (event: Event) => void): AbortListenerDisposable {
  if (signal.aborted) {
    queueMicrotask(() => listener(new Event("abort")));
  } else {
    signal.addEventListener("abort", listener, { once: true });
  }
  return new AbortListenerDisposable(signal, listener);
}
