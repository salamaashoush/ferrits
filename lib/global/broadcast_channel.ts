// WHATWG / Node `BroadcastChannel` global in pure TypeScript.

export interface BroadcastMessageEvent {
  readonly type: string;
  readonly data: unknown;
  readonly origin: string;
  readonly lastEventId: string;
  readonly source: null;
  readonly ports: readonly unknown[];
}

type BroadcastListener = (ev: BroadcastMessageEvent) => void;

const channels = new Map<string, Set<BroadcastChannel>>();

export class BroadcastChannel {
  get [Symbol.toStringTag](): string {
    return "BroadcastChannel";
  }

  readonly name: string;
  #closed = false;
  #listeners = new Map<string, Set<BroadcastListener>>();
  onmessage: BroadcastListener | null = null;
  onmessageerror: BroadcastListener | null = null;

  constructor(name: string) {
    this.name = String(name);
    let group = channels.get(this.name);
    if (!group) {
      group = new Set<BroadcastChannel>();
      channels.set(this.name, group);
    }
    group.add(this);
  }

  addEventListener(type: string, listener: BroadcastListener): void {
    let set = this.#listeners.get(type);
    if (!set) {
      set = new Set<BroadcastListener>();
      this.#listeners.set(type, set);
    }
    set.add(listener);
  }

  removeEventListener(type: string, listener: BroadcastListener): void {
    const set = this.#listeners.get(type);
    if (set) set.delete(listener);
  }

  dispatchEvent(ev: BroadcastMessageEvent): boolean {
    if (ev.type === "message" && this.onmessage) {
      this.onmessage(ev);
    } else if (ev.type === "messageerror" && this.onmessageerror) {
      this.onmessageerror(ev);
    }
    const set = this.#listeners.get(ev.type);
    if (set) {
      for (const fn of [...set]) fn(ev);
    }
    return true;
  }

  postMessage(message: unknown): void {
    if (this.#closed) {
      throw new Error("BroadcastChannel is closed");
    }
    const group = channels.get(this.name);
    if (!group) return;
    const targets: BroadcastChannel[] = [];
    for (const peer of group) {
      if (peer !== this && !peer.#closed) targets.push(peer);
    }
    if (targets.length === 0) return;
    const cloned = structuredClone(message);
    queueMicrotask(() => {
      for (let i = 0; i < targets.length; i++) {
        const peer = targets[i]!;
        if (peer.#closed) continue;
        const ev: BroadcastMessageEvent = {
          type: "message",
          data: i === 0 ? cloned : structuredClone(cloned),
          origin: "",
          lastEventId: "",
          source: null,
          ports: [],
        };
        peer.dispatchEvent(ev);
      }
    });
  }

  close(): void {
    if (this.#closed) return;
    this.#closed = true;
    const group = channels.get(this.name);
    if (group) {
      group.delete(this);
      if (group.size === 0) channels.delete(this.name);
    }
  }

  ref(): this {
    return this;
  }

  unref(): this {
    return this;
  }
}
