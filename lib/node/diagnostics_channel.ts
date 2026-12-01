// `node:diagnostics_channel` — pure TypeScript implementation over `Map` and
// copy-on-write subscriber lists (zero allocation on `publish`, zero C glue).

type AnySubscriber = (message: any, name: string) => void;

class ChannelCore {
  readonly name: string;
  subs: AnySubscriber[] = [];

  constructor(name: string) {
    this.name = name;
  }

  get hasSubscribers(): boolean {
    return this.subs.length > 0;
  }

  subscribe(fn: AnySubscriber): void {
    // Copy-on-write so mutating subscriptions inside a publish callback never
    // disturbs the dispatch currently in flight, matching Node.
    const next = this.subs.slice();
    next.push(fn);
    this.subs = next;
  }

  unsubscribe(fn: AnySubscriber): boolean {
    const idx = this.subs.indexOf(fn);
    if (idx === -1) return false;
    const next = this.subs.slice();
    next.splice(idx, 1);
    this.subs = next;
    return true;
  }

  publish(message: any): void {
    const list = this.subs;
    for (let i = 0; i < list.length; i++) {
      list[i]!(message, this.name);
    }
  }
}

const cores = new Map<string, ChannelCore>();
const instances = new Map<string, unknown>();

function coreOf(name: string): ChannelCore {
  let core = cores.get(name);
  if (!core) {
    core = new ChannelCore(name);
    cores.set(name, core);
  }
  return core;
}

export class Channel<T = unknown> {
  readonly name: string;
  #core: ChannelCore;

  constructor(name: string) {
    const core = coreOf(name);
    this.name = core.name;
    this.#core = core;
  }

  get hasSubscribers(): boolean {
    return this.#core.hasSubscribers;
  }

  publish(message: T): void {
    this.#core.publish(message);
  }

  subscribe(onMessage: (message: T, name: string) => void): void {
    this.#core.subscribe(onMessage as AnySubscriber);
  }

  unsubscribe(onMessage: (message: T, name: string) => void): boolean {
    return this.#core.unsubscribe(onMessage as AnySubscriber);
  }
}

export interface TracingChannelSubscribers<T = unknown> {
  start?: (message: T, name: string) => void;
  end?: (message: T, name: string) => void;
  asyncStart?: (message: T, name: string) => void;
  asyncEnd?: (message: T, name: string) => void;
  error?: (message: T, name: string) => void;
}

export class TracingChannel<T = unknown> {
  readonly start: Channel<T>;
  readonly end: Channel<T>;
  readonly asyncStart: Channel<T>;
  readonly asyncEnd: Channel<T>;
  readonly error: Channel<T>;

  constructor(name: string) {
    this.start = channel<T>(`tracing:${name}:start`);
    this.end = channel<T>(`tracing:${name}:end`);
    this.asyncStart = channel<T>(`tracing:${name}:asyncStart`);
    this.asyncEnd = channel<T>(`tracing:${name}:asyncEnd`);
    this.error = channel<T>(`tracing:${name}:error`);
  }

  get hasSubscribers(): boolean {
    return (
      this.start.hasSubscribers ||
      this.end.hasSubscribers ||
      this.asyncStart.hasSubscribers ||
      this.asyncEnd.hasSubscribers ||
      this.error.hasSubscribers
    );
  }

  subscribe(subscribers: TracingChannelSubscribers<T>): void {
    if (subscribers.start) this.start.subscribe(subscribers.start);
    if (subscribers.end) this.end.subscribe(subscribers.end);
    if (subscribers.asyncStart) this.asyncStart.subscribe(subscribers.asyncStart);
    if (subscribers.asyncEnd) this.asyncEnd.subscribe(subscribers.asyncEnd);
    if (subscribers.error) this.error.subscribe(subscribers.error);
  }

  unsubscribe(subscribers: TracingChannelSubscribers<T>): boolean {
    // Node's semantics: remove every present handler without short-circuiting,
    // and return true only if every present handler was subscribed.
    let all = true;
    if (subscribers.start) all = this.start.unsubscribe(subscribers.start) && all;
    if (subscribers.end) all = this.end.unsubscribe(subscribers.end) && all;
    if (subscribers.asyncStart) all = this.asyncStart.unsubscribe(subscribers.asyncStart) && all;
    if (subscribers.asyncEnd) all = this.asyncEnd.unsubscribe(subscribers.asyncEnd) && all;
    if (subscribers.error) all = this.error.unsubscribe(subscribers.error) && all;
    return all;
  }

  traceSync<R>(fn: () => R, context: T): R {
    if (!this.hasSubscribers) {
      return fn();
    }
    this.start.publish(context);
    try {
      const result = fn();
      this.end.publish(context);
      return result;
    } catch (err) {
      this.error.publish(context);
      this.end.publish(context);
      throw err;
    }
  }

  async tracePromise<R>(fn: () => Promise<R>, context: T): Promise<R> {
    if (!this.hasSubscribers) {
      return await fn();
    }
    this.start.publish(context);
    let promise: Promise<R>;
    try {
      promise = fn();
    } catch (err) {
      this.error.publish(context);
      this.end.publish(context);
      throw err;
    }
    this.end.publish(context);
    try {
      const result = await promise;
      this.asyncStart.publish(context);
      this.asyncEnd.publish(context);
      return result;
    } catch (err) {
      this.error.publish(context);
      this.asyncStart.publish(context);
      this.asyncEnd.publish(context);
      throw err;
    }
  }
}

export function channel<T = unknown>(name: string): Channel<T> {
  const existing = instances.get(name);
  if (existing instanceof Channel) {
    return existing as Channel<T>;
  }
  const ch = new Channel<T>(name);
  instances.set(name, ch);
  return ch;
}

export function tracingChannel<T = unknown>(name: string): TracingChannel<T> {
  return new TracingChannel<T>(name);
}

export function subscribe(name: string, onMessage: (message: unknown, name: string) => void): void {
  coreOf(name).subscribe(onMessage as AnySubscriber);
}

export function unsubscribe(name: string, onMessage: (message: unknown, name: string) => void): boolean {
  const core = cores.get(name);
  if (!core) return false;
  return core.unsubscribe(onMessage as AnySubscriber);
}

export function hasSubscribers(name: string): boolean {
  const core = cores.get(name);
  return core ? core.hasSubscribers : false;
}
