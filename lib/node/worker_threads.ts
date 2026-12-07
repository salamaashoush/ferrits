// `node:worker_threads` overlay over `tsllvm:internal/worker_threads`.
// Re-exports `BroadcastChannel` and implements `markAsUntransferable`,
// `isMarkedAsUntransferable`, and `markAsUncloneable`.

export { BroadcastChannel } from "../global/broadcast_channel.ts";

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
