// `node:worker_threads` overlay over `ferrits:internal/worker_threads`.
// Re-exports `BroadcastChannel`, implements `markAsUntransferable`,
// `isMarkedAsUntransferable`, `markAsUncloneable`, and `resourceLimits`.

export { BroadcastChannel } from "../global/broadcast_channel.ts";
export { locks } from "../global/locks.ts";

export interface ResourceLimits {
  maxYoungGenerationSizeMb?: number;
  maxOldGenerationSizeMb?: number;
  codeRangeSizeMb?: number;
  stackSizeMb?: number;
}

export const SHARE_ENV = Symbol.for("nodejs.worker_threads.SHARE_ENV");

export const resourceLimits: ResourceLimits = {};

declare global {
  interface Worker {
    readonly resourceLimits: ResourceLimits;
    readonly stdin: null;
    readonly stdout: null;
    readonly stderr: null;
  }
}

Object.defineProperty(Worker.prototype, "resourceLimits", {
  get() {
    return {};
  },
});

Object.defineProperty(Worker.prototype, "stdin", {
  get() {
    return null;
  },
});

Object.defineProperty(Worker.prototype, "stdout", {
  get() {
    return null;
  },
});

Object.defineProperty(Worker.prototype, "stderr", {
  get() {
    return null;
  },
});

const untransferable = new WeakSet<object>();
const uncloneable = new WeakSet<object>();

export function markAsUntransferable(object: object): void {
  if (object !== null && typeof object === "object") {
    untransferable.add(object);
  }
}

export function isMarkedAsUntransferable(object: object): boolean {
  if (object === null || typeof object !== "object") return false;
  return untransferable.has(object);
}

export function markAsUncloneable(object: object): void {
  if (object !== null && typeof object === "object") {
    uncloneable.add(object);
  }
}
