// `node:domain` — pure TypeScript implementation of Node's Domain module
// built over `EventEmitter` from `node:events`.

import { EventEmitter } from "./events.ts";

export const _stack: Domain[] = [];
export let active: Domain | null = null;

function updateActive(): void {
  active = _stack.length > 0 ? _stack[_stack.length - 1]! : null;
}

const emitterDomains = new WeakMap<object, Domain>();

export class Domain extends EventEmitter {
  members: object[] = [];

  constructor() {
    super();
  }

  enter(): void {
    _stack.push(this);
    active = this;
  }

  exit(): void {
    const index = _stack.lastIndexOf(this);
    if (index === -1) return;
    _stack.splice(index);
    updateActive();
  }

  add(emitter: EventEmitter | object): void {
    const prev = emitterDomains.get(emitter);
    if (prev === this) return;
    if (prev !== undefined) {
      prev.remove(emitter);
    }
    if (this.members.indexOf(emitter) === -1) {
      this.members.push(emitter);
    }
    emitterDomains.set(emitter, this);
    if (emitter instanceof EventEmitter) {
      const self = this;
      const forward = (err: unknown): void => {
        if (emitterDomains.get(emitter) === self) {
          self.emit("error", err);
        }
      };
      // Only forward when the emitter has no other error listeners.
      if (emitter.listenerCount("error") === 0) {
        emitter.on("error", forward);
      }
    }
  }

  remove(emitter: EventEmitter | object): void {
    if (emitterDomains.get(emitter) === this) {
      emitterDomains.delete(emitter);
    }
    const idx = this.members.indexOf(emitter);
    if (idx !== -1) {
      this.members.splice(idx, 1);
    }
  }

  run<T, A extends unknown[]>(fn: (...args: A) => T, ...args: A): T {
    this.enter();
    try {
      return fn(...args);
    } finally {
      this.exit();
    }
  }

  bind<T, A extends unknown[]>(cb: (...args: A) => T): (...args: A) => T {
    const self = this;
    return (...args: A): T => {
      self.enter();
      try {
        return cb(...args);
      } finally {
        self.exit();
      }
    };
  }

  intercept<T, A extends unknown[]>(
    cb: (...args: A) => T,
  ): (err: unknown, ...args: A) => T | undefined {
    const self = this;
    return (err: unknown, ...args: A): T | undefined => {
      if (err) {
        self.emit("error", err);
        return undefined;
      }
      self.enter();
      try {
        return cb(...args);
      } finally {
        self.exit();
      }
    };
  }
}

export function create(): Domain {
  return new Domain();
}

export function createDomain(): Domain {
  return new Domain();
}
