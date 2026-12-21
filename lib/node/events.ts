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

// The type a name's slot is made at. An emitter with an event map has it
// from the map. One without has it from what the program writes: a listener's
// own parameters where one is added, and the arguments an emit passes, so
// `new EventEmitter()` with `on("data", (n: number) => ...)` and
// `emit("data", i)` holds and calls the listener as a `(n: number) => void`
// with nothing adapted or boxed between. Where the two disagree the slot
// says so once (`SlotBase.mixed`) and every listener under the name is
// called through `Fn` from then on.
type SlotArgs<Events extends EventMap<Events>, EventName extends string | symbol, L> = IfEventMap<
  Events,
  Args<Events, EventName>,
  L extends (...args: infer P) => void ? P : any[]
>;
type EmitArgs<Events extends EventMap<Events>, EventName extends string | symbol, A extends unknown[]> = IfEventMap<
  Events,
  Args<Events, EventName>,
  A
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

/// What marks a registration made by `once`, one per registration, so the
/// one that fires is the one taken off however often the same listener was
/// added. `fired` is node's flag on its wrapper: an emit or a call through
/// `rawListeners`' wrapper sets it, and `off` does not.
class OnceToken {
  fired = false;
}

/// A name's listeners, held at the type its events carry: `Slot<[number]>`
/// for a `data: [number]`, `Slot<any[]>` for an emitter with no event map.
/// What every operation but a typed emit reads goes through here.
abstract class SlotBase {
  // How many listeners, kept beside the lists so asking costs no call.
  count = 0;
  // Whether the name was reached at another type than the slot's, after
  // which it is asked for at its own no more.
  mixed = false;
  // Whether this is the slot such a name is remade as, holding every
  // listener as `Fn` so each is handed whatever an emit passes.
  untyped = false;
  // When the name last went from no listeners to one, which is where node's
  // `_events` puts the key back and so where `eventNames` lists it.
  order = 0;

  abstract origin(i: number): Fn;
  abstract tokenAt(i: number): OnceToken | undefined;
  abstract addUntyped(fn: Fn, token: OnceToken | undefined, prepend: boolean): void;
  abstract without(i: number): void;
  abstract find(listener: Fn): number;

  findToken(token: OnceToken): number {
    for (let i = 0; i < this.count; i++) if (this.tokenAt(i) === token) return i;
    return -1;
  }

  originList(): Fn[] {
    const out: Fn[] = [];
    for (let i = 0; i < this.count; i++) out.push(this.origin(i));
    return out;
  }

  tokenList(): (OnceToken | undefined)[] {
    const out: (OnceToken | undefined)[] = [];
    for (let i = 0; i < this.count; i++) out.push(this.tokenAt(i));
    return out;
  }
}

class Slot<A extends unknown[]> extends SlotBase {
  // A lone listener is held as itself and two or more as a list, so a name a
  // request listens on once and lets go of costs no array. Every list is
  // replaced rather than written, so an emit walks the one it read. Beside
  // each, the token of a `once`, where there is one: a `once` is the listener
  // itself and not a wrapper, and an emit takes its registration off before
  // calling it.
  one: ((...args: A) => void) | undefined = undefined;
  oneToken: OnceToken | undefined = undefined;
  fns: ((...args: A) => void)[] | undefined = undefined;
  tokens: (OnceToken | undefined)[] | undefined = undefined;

  at(i: number): (...args: A) => void {
    return this.count === 1 ? this.one! : this.fns![i]!;
  }

  origin(i: number): Fn {
    return this.at(i) as Fn;
  }

  tokenAt(i: number): OnceToken | undefined {
    if (this.count === 1) return this.oneToken;
    return this.tokens === undefined ? undefined : this.tokens[i];
  }

  put(fn: (...args: A) => void, token: OnceToken | undefined, prepend: boolean): void {
    if (this.count === 0) {
      this.one = fn;
      this.oneToken = token;
      this.count = 1;
      return;
    }
    if (this.count === 1) {
      const first = this.one!;
      const firstToken = this.oneToken;
      this.fns = prepend ? [fn, first] : [first, fn];
      if (token !== undefined || firstToken !== undefined) {
        this.tokens = prepend ? [token, firstToken] : [firstToken, token];
      }
      this.one = undefined;
      this.oneToken = undefined;
      this.count = 2;
      return;
    }
    const fns = this.fns!;
    if (token !== undefined || this.tokens !== undefined) {
      const tokens = this.tokens ?? fns.map((): OnceToken | undefined => undefined);
      this.tokens = prepend ? [token, ...tokens] : [...tokens, token];
    }
    this.fns = prepend ? [fn, ...fns] : [...fns, fn];
    this.count++;
  }

  /// One registered at a type this slot was not made at, which a name
  /// reached through a wider type adds: held here at this slot's type, so
  /// it is called with the arguments each emit of the name passes.
  addUntyped(fn: Fn, token: OnceToken | undefined, prepend: boolean): void {
    this.put(fn as (...args: A) => void, token, prepend);
  }

  without(i: number): void {
    if (this.count === 1) {
      // Kept for the next `on` of the name rather than taken out of the
      // table, which is the add-and-remove a `once` and a request's
      // listeners make over and over.
      this.one = undefined;
      this.oneToken = undefined;
      this.count = 0;
      return;
    }
    if (this.count === 2) {
      const other = 1 - i;
      this.one = this.fns![other];
      this.oneToken = this.tokens === undefined ? undefined : this.tokens[other];
      this.fns = undefined;
      this.tokens = undefined;
      this.count = 1;
      return;
    }
    this.fns = this.fns!.filter((_, j) => j !== i);
    if (this.tokens !== undefined) this.tokens = this.tokens.filter((_, j) => j !== i);
    this.count--;
  }

  /// The last registration of a listener, which is the one node takes off.
  find(listener: Fn): number {
    for (let i = this.count - 1; i >= 0; i--) if (this.at(i) === listener) return i;
    return -1;
  }

  /// The same, for a listener at this slot's own type, which `off` is handed.
  findTyped(listener: (...args: A) => void): number {
    for (let i = this.count - 1; i >= 0; i--) if (this.at(i) === listener) return i;
    return -1;
  }
}

/// A slot at the type `A`, or `undefined` for one made at another, which a
/// name reached through a wider type finds (`emit(name as string)`, or
/// `events.once` over a typed emitter). The assertion saying so is the only
/// throw here.
function typedSlot<A extends unknown[]>(base: SlotBase): Slot<A> | undefined {
  if (base.mixed) return undefined;
  try {
    return base as Slot<A>;
  } catch {
    base.mixed = true;
    return undefined;
  }
}

/// Non-generic storage and core machinery shared across every `EventEmitter<T>`
/// instantiation so each event map does not duplicate fields, maps, or emit/add
/// bodies per literal event name.
class EventEmitterBase {
  // One slot per name, holding the listeners at the type the name's events
  // carry, so an emit calls each with its own arguments and builds nothing.
  // Made at the first listener: most emitters a server makes per request never
  // get one, and the table was two allocations each.
  #slots: Map<string | symbol, SlotBase> | null = null;
  // The name `emit` looked up last and what it found, so a stream emitting
  // `data` per chunk asks the map once rather than per chunk. Any change to
  // the map forgets it.
  #lastName: string | symbol | undefined = undefined;
  #lastSlot: SlotBase | undefined = undefined;
  // Names whose slot is there with no listeners in it. They are kept so a
  // name added and removed again reuses its slot, and taken out once they are
  // as many as the rest, so a name made once per request does not stay.
  #empty = 0;
  #seq = 0;
  #max: number | undefined = undefined;
  #warned: Set<string | symbol> | null = null;
  #capture: boolean;
  // Whether an `errorMonitor` listener has ever been added, which is what
  // makes an `emit` ask whether it is emitting an `error`.
  #monitored = false;
  // Set by `once` and `prependOnceListener` for the `on` or `prependListener`
  // each goes through, which is node's order: a subclass's `on` sees a `once`
  // as `Readable`'s must, to start flowing for `once("data")`.
  #onceNext = false;

  // The wrappers `rawListeners` has answered for `once` registrations, both
  // ways round, so the same one comes back each time and `off` given one
  // takes its registration off as node's does.
  #wrappers: Map<OnceToken, Fn> | undefined = undefined;
  #wrapped: Map<Fn, OnceToken> | undefined = undefined;

  constructor(options?: EventEmitterOptions) {
    this.#capture = options?.captureRejections ?? defaultCapture;
  }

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

  /// Fast check for whether any listener is currently registered.
  _hasAnyListeners(): boolean {
    const slots = this.#slots;
    return slots !== null && slots.size > this.#empty;
  }

  /// The slot under a name where it holds a listener.
  protected _live(name: string | symbol): SlotBase | undefined {
    const slot = this.#slots?.get(name);
    return slot !== undefined && slot.count > 0 ? slot : undefined;
  }

  #emptied(): void {
    this.#empty++;
    const slots = this.#slots;
    if (!slots || this.#empty <= 8 || this.#empty * 2 < slots.size) return;
    for (const [name, slot] of [...slots]) {
      if (slot.count === 0) slots.delete(name);
    }
    this.#lastName = undefined;
    this.#empty = 0;
  }

  protected _takeOnce(): boolean {
    const once = this.#onceNext;
    this.#onceNext = false;
    return once;
  }

  protected _setOnceNext(value: boolean): void {
    this.#onceNext = value;
  }

  protected _addSlot<A extends unknown[]>(name: string | symbol, listener: (...a: A) => void, once: boolean, prepend: boolean): void {
    if (typeof listener !== "function") throw invalidListener(listener);
    // Before it is added, so a `newListener` listener that registers for the
    // same name lands ahead of this one.
    if (this._live("newListener") !== undefined) {
      const added = listener as Fn;
      this._emitSlot<[string | symbol, Fn]>("newListener", [name, added]);
    }
    if (name === kErrorMonitor) this.#monitored = true;
    let base = this.#slots?.get(name);
    let slot = base === undefined ? undefined : typedSlot<A>(base);
    if (base !== undefined && base.count === 0) {
      this.#empty--;
      // An empty one made at another type is remade at this one.
      if (slot === undefined) base = undefined;
    }
    if (base === undefined) {
      const made = new Slot<A>();
      (this.#slots ??= new Map()).set(name, made);
      this.#lastName = undefined;
      base = made;
      slot = made;
    }
    if (slot === undefined && !base.untyped && base.count > 0) {
      base = this.#widenSlot(name, base);
    }
    if (base.count === 0) base.order = ++this.#seq;
    const token = once ? new OnceToken() : undefined;
    // As `Fn` only where it has to be one: a cast to it is an adapter.
    if (slot === undefined) base.addUntyped(listener as Fn, token, prepend);
    else slot.put(listener, token, prepend);
    this.#checkMaxListeners(name, base.count);
  }

  #widenSlot(name: string | symbol, base: SlotBase): SlotBase {
    const wide = new Slot<any[]>();
    wide.untyped = true;
    wide.mixed = true;
    wide.order = base.order;
    for (let i = 0; i < base.count; i++) wide.put(base.origin(i), base.tokenAt(i), false);
    (this.#slots ??= new Map()).set(name, wide);
    this.#lastName = undefined;
    return wide;
  }

  #checkMaxListeners(name: string | symbol, length: number): void {
    const max = this.getMaxListeners();
    if (max > 0 && length > max && !this.#warned?.has(name)) {
      (this.#warned ??= new Set()).add(name);
      const what = typeof name === "symbol" ? name.toString() : name;
      process.emitWarning(
        `Possible EventEmitter memory leak detected. ${length} ${what} listeners added to [${this.constructor.name}]. MaxListeners is ${max}. Use emitter.setMaxListeners() to increase limit`,
        "MaxListenersExceededWarning",
      );
    }
  }

  /// A `once` firing: its registration comes off before it runs. Not there
  /// any more, it was taken off by an earlier call that fired it.
  #fire(name: string | symbol, slot: SlotBase, token: OnceToken): boolean {
    if (token.fired) return false;
    token.fired = true;
    this.#removeAt(name, slot, slot.findToken(token));
    return true;
  }

  protected _wrapperFor(name: string | symbol, token: OnceToken, listener: Fn): Fn {
    const known = this.#wrappers?.get(token);
    if (known !== undefined) return known;
    const wrapper = (...args: any[]): void => {
      const slot = this.#slots?.get(name);
      if (token.fired) return;
      if (slot === undefined) {
        token.fired = true;
      } else {
        this.#fire(name, slot, token);
      }
      listener.apply(this, args);
    };
    (this.#wrappers ??= new Map()).set(token, wrapper);
    (this.#wrapped ??= new Map()).set(wrapper, token);
    return wrapper;
  }

  /// `off` with the listener at its name's own type, found without making
  /// the adapter a cast to `Fn` would.
  protected _removeSlot<A extends unknown[]>(name: string | symbol, listener: (...a: A) => void): void {
    const base = this.#slots?.get(name);
    if (base === undefined) return;
    if (this.#wrapped !== undefined) {
      const token = this.#wrapped.get(listener as Fn);
      if (token !== undefined) {
        this.#removeAt(name, base, base.findToken(token));
        return;
      }
    }
    const slot = typedSlot<A>(base);
    const i = slot !== undefined
      ? slot.findTyped(listener)
      : base.find(listener as Fn);
    this.#removeAt(name, base, i);
  }

  #removeAt(name: string | symbol, slot: SlotBase, i: number): void {
    if (i < 0) return;
    const token = slot.tokenAt(i);
    if (token !== undefined && this.#wrappers !== undefined) {
      const wrapper = this.#wrappers.get(token);
      if (wrapper !== undefined) {
        this.#wrappers.delete(token);
        this.#wrapped!.delete(wrapper);
      }
    }
    // Asked again once it is gone, as node does: taking the last
    // `removeListener` listener off reports nothing, and one still there
    // after was there before.
    const removed: Fn | undefined = this._live("removeListener") !== undefined ? slot.origin(i) : undefined;
    slot.without(i);
    if (slot.count === 0) this.#emptied();
    if (this._live("removeListener") !== undefined) {
      this._emitSlot<[string | symbol, Fn]>("removeListener", [name, removed!]);
    }
  }

  protected _removeAllFast(eventName?: string | symbol): void {
    if (eventName === undefined) {
      this.#slots?.clear();
      this.#lastName = undefined;
      this.#empty = 0;
      this.#wrappers = undefined;
      this.#wrapped = undefined;
      return;
    }
    const slot = this.#slots?.get(eventName);
    if (slot !== undefined) {
      for (let i = slot.count - 1; i >= 0; i--) {
        const token = slot.tokenAt(i);
        const wrapper = token === undefined ? undefined : this.#wrappers?.get(token);
        if (wrapper !== undefined) {
          this.#wrappers!.delete(token!);
          this.#wrapped!.delete(wrapper);
        }
      }
      if (slot.count === 0) this.#empty--;
    }
    this.#slots?.delete(eventName);
    this.#lastName = undefined;
  }

  protected _clearSlots(): void {
    this.#slots?.clear();
    this.#lastName = undefined;
    this.#empty = 0;
  }

  protected _emitSlot<A extends unknown[]>(name: string | symbol, args: A): boolean {
    const slots = this.#slots;
    if (slots === null) {
      if (name === "error") this.#erroring(undefined, args);
      return false;
    }
    let base: SlotBase | undefined;
    if (name === this.#lastName) {
      base = this.#lastSlot;
    } else {
      base = slots.get(name);
      this.#lastName = name;
      this.#lastSlot = base;
    }
    // An `error` is special only where nothing listens for it or something
    // monitors it, so the name is compared in those two cases alone.
    if (base === undefined || base.count === 0) {
      if (name === "error") this.#erroring(undefined, args);
      return false;
    }
    if (this.#monitored && name === "error") this.#erroring(base, args);
    if (this.#capture) {
      this.#capturing(base, name, args);
      return true;
    }
    const slot = typedSlot<A>(base);
    if (slot === undefined) {
      this.#callAll(name, base, args);
      return true;
    }
    const one = slot.one;
    if (one !== undefined) {
      const token = slot.oneToken;
      if (token !== undefined && !this.#fire(name, base, token)) return true;
      one.apply(this, args);
      return true;
    }
    const fns = slot.fns!;
    const tokens = slot.tokens;
    if (tokens === undefined) {
      for (let i = 0; i < fns.length; i++) fns[i]!.apply(this, args);
      return true;
    }
    for (let i = 0; i < fns.length; i++) {
      const token = tokens[i];
      if (token !== undefined && !this.#fire(name, base, token)) continue;
      fns[i]!.apply(this, args);
    }
    return true;
  }

  /// Every listener through `Fn`, for a name reached at another type than
  /// its slot's, and for `errorMonitor`.
  #callAll(name: string | symbol, slot: SlotBase, args: unknown[]): void {
    const fns = slot.originList();
    const tokens = slot.tokenList();
    for (let i = 0; i < fns.length; i++) {
      const token = tokens[i];
      if (token !== undefined && !this.#fire(name, slot, token)) continue;
      fns[i]!.apply(this, args);
    }
  }

  /// `errorMonitor` hears an `error` first, and one nothing listens for is
  /// thrown.
  #erroring(slot: SlotBase | undefined, args: unknown[]): void {
    const monitors = this._live(kErrorMonitor);
    if (monitors !== undefined) this.#callAll(kErrorMonitor, monitors, args);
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
    const fns = slot.originList();
    const tokens = slot.tokenList();
    for (let i = 0; i < fns.length; i++) {
      const token = tokens[i];
      if (token !== undefined && !this.#fire(name, slot, token)) continue;
      const result: unknown = (fns[i]! as (...a: unknown[]) => unknown).apply(this, kept);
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
    this._emitSlot<[unknown]>("error", [reason]);
  }

  protected _listenerCount(eventName: string | symbol, listener?: Fn): number {
    const slot = this.#slots?.get(eventName);
    if (slot === undefined) return 0;
    if (listener === undefined) return slot.count;
    const token = this.#wrapped?.get(listener);
    let n = 0;
    for (let i = 0; i < slot.count; i++) {
      if (slot.origin(i) === listener || (token !== undefined && slot.tokenAt(i) === token)) n++;
    }
    return n;
  }

  protected _listeners(eventName: string | symbol): Fn[] {
    const slot = this.#slots?.get(eventName);
    if (slot === undefined) return [];
    return slot.originList();
  }

  protected _rawListeners(eventName: string | symbol): Fn[] {
    const slot = this.#slots?.get(eventName);
    if (slot === undefined) return [];
    const out: Fn[] = [];
    for (let i = 0; i < slot.count; i++) {
      const token = slot.tokenAt(i);
      out.push(token === undefined ? slot.origin(i) : this._wrapperFor(eventName, token, slot.origin(i)));
    }
    return out;
  }

  eventNames(): (string | symbol)[] {
    const indices: [number, string][] = [];
    const strings: [number, string][] = [];
    const symbols: [number, symbol][] = [];
    for (const [name, slot] of this.#slots ?? new Map<string | symbol, SlotBase>()) {
      if (slot.count === 0) continue;
      if (typeof name === "symbol") {
        symbols.push([slot.order, name]);
        continue;
      }
      const at = indexKey(name);
      if (at >= 0) indices.push([at, name]);
      else strings.push([slot.order, name]);
    }
    indices.sort((a, b) => a[0] - b[0]);
    strings.sort((a, b) => a[0] - b[0]);
    symbols.sort((a, b) => a[0] - b[0]);
    const out: (string | symbol)[] = indices.map((pair) => pair[1]);
    for (const s of strings) out.push(s[1]);
    for (const s of symbols) out.push(s[1]);
    return out;
  }
}

export class EventEmitter<T extends EventMap<T> = any> extends EventEmitterBase {
  constructor(options?: EventEmitterOptions) {
    super(options);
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

  addListener<E extends string | symbol, L extends Listener<T, E>>(eventName: EventNames<T, E>, listener: L): this {
    this._addSlot<SlotArgs<T, E, L>>(eventName, listener as (...a: SlotArgs<T, E, L>) => void, this._takeOnce(), false);
    return this;
  }

  on<E extends string | symbol, L extends Listener<T, E>>(eventName: EventNames<T, E>, listener: L): this {
    this._addSlot<SlotArgs<T, E, L>>(eventName, listener as (...a: SlotArgs<T, E, L>) => void, this._takeOnce(), false);
    return this;
  }

  prependListener<E extends string | symbol, L extends Listener<T, E>>(eventName: EventNames<T, E>, listener: L): this {
    this._addSlot<SlotArgs<T, E, L>>(eventName, listener as (...a: SlotArgs<T, E, L>) => void, this._takeOnce(), true);
    return this;
  }

  once<E extends string | symbol, L extends Listener<T, E>>(eventName: EventNames<T, E>, listener: L): this {
    if (typeof listener !== "function") throw invalidListener(listener);
    this._setOnceNext(true);
    this.on<E, L>(eventName, listener);
    this._setOnceNext(false);
    return this;
  }

  prependOnceListener<E extends string | symbol, L extends Listener<T, E>>(eventName: EventNames<T, E>, listener: L): this {
    if (typeof listener !== "function") throw invalidListener(listener);
    this._setOnceNext(true);
    this.prependListener<E, L>(eventName, listener);
    this._setOnceNext(false);
    return this;
  }

  off<E extends string | symbol, L extends Listener<T, E>>(eventName: EventNames<T, E>, listener: L): this {
    this._removeSlot<SlotArgs<T, E, L>>(eventName, listener as (...a: SlotArgs<T, E, L>) => void);
    return this;
  }

  removeListener<E extends string | symbol, L extends Listener<T, E>>(eventName: EventNames<T, E>, listener: L): this {
    this._removeSlot<SlotArgs<T, E, L>>(eventName, listener as (...a: SlotArgs<T, E, L>) => void);
    return this;
  }

  removeAllListeners<E extends string | symbol>(eventName?: EventNames<T, E>): this {
    if (this._live("removeListener") === undefined) {
      this._removeAllFast(eventName);
      return this;
    }
    // With a `removeListener` listener there, each removal is reported, and
    // `removeListener`'s own go last so they hear every other one.
    if (eventName === undefined) {
      for (const name of this.eventNames()) {
        if (name !== "removeListener") this.removeAllListeners(name as EventNames<T, E>);
      }
      this.removeAllListeners("removeListener" as EventNames<T, E>);
      this._clearSlots();
      return this;
    }
    const slot = this._live(eventName);
    if (slot === undefined) return this;
    // Last to first, each by what it was registered as, as node's walk over
    // its own copy of the list does.
    const origins = slot.originList();
    const tokens = slot.tokenList();
    // Through `removeListener`, as node's walk is, so a subclass that
    // overrides it hears each one; a `once` registration as the wrapper
    // node would hand it.
    for (let i = origins.length - 1; i >= 0; i--) {
      const token = tokens[i];
      const fn = token === undefined ? origins[i]! : this._wrapperFor(eventName, token, origins[i]!);
      this.removeListener<E, Fn>(eventName, fn);
    }
    return this;
  }

  emit<E extends string | symbol, A extends Args<T, E>>(eventName: EventNames<T, E>, ...args: A): boolean {
    return this._emitSlot<EmitArgs<T, E, A>>(eventName, args as EmitArgs<T, E, A>);
  }

  listenerCount<E extends string | symbol>(eventName: EventNames<T, E>, listener?: Listener<T, E>): number {
    return this._listenerCount(eventName, listener as Fn | undefined);
  }

  listeners<E extends string | symbol>(eventName: EventNames<T, E>): Listener<T, E>[] {
    return this._listeners(eventName).map((f) => f as Listener<T, E>);
  }

  rawListeners<E extends string | symbol>(eventName: EventNames<T, E>): Listener<T, E>[] {
    return this._rawListeners(eventName).map((f) => f as Listener<T, E>);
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

export const kMaxEventTargetListeners = Symbol.for("nodejs.kMaxEventTargetListeners");
export const kMaxEventTargetListenersWarned = Symbol.for("nodejs.kMaxEventTargetListenersWarned");

export function init(emitter: EventEmitter): void {
  // Legacy Node helper kept for EventEmitter subclass initialization.
  emitter.setMaxListeners(emitter.getMaxListeners());
}

export interface EventEmitterAsyncResourceOptions {
  name?: string;
  triggerAsyncId?: number;
  requireManualDestroy?: boolean;
  captureRejections?: boolean;
}

export class EventEmitterAsyncResource<Events = any> extends EventEmitter<Events> {
  readonly asyncId: number;
  readonly triggerAsyncId: number;
  readonly asyncResource: { name: string; emitDestroy(): void };

  constructor(options?: string | EventEmitterAsyncResourceOptions) {
    super(typeof options === "object" && options !== null ? { captureRejections: options.captureRejections } : undefined);
    const name = typeof options === "string" ? options : (options?.name ?? "EventEmitterAsyncResource");
    this.asyncId = 1;
    this.triggerAsyncId = typeof options === "object" && options?.triggerAsyncId !== undefined ? options.triggerAsyncId : 0;
    this.asyncResource = { name, emitDestroy(): void {} };
  }

  emitDestroy(): void {
    this.asyncResource.emitDestroy();
  }

  override emit(eventName: string | symbol, ...args: any[]): boolean {
    return super.emit(eventName, ...args);
  }
}
