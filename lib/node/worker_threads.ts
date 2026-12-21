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

export const resourceLimits: ResourceLimits = {};

declare global {
  interface Worker {
    readonly resourceLimits: ResourceLimits;
  }
}

Object.defineProperty(Worker.prototype, "resourceLimits", {
  get() {
    return {};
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
