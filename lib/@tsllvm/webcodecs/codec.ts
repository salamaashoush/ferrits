// What every WebCodecs codec shares: its states, the messages Chrome words its
// refusals in, and a queue of control messages worked through a task at a
// time, which is the standard's control message queue with Chrome's order.

import { domException } from "./buffers.ts";

export type CodecState = "unconfigured" | "configured" | "closed";

export type WebCodecsErrorCallback = (error: DOMException) => void;

export function prefix(method: string, owner: string): string {
  return `Failed to execute '${method}' on '${owner}': `;
}

// Chrome names the operation it checked in the message and the method the
// program called in the prefix, which differ for `configure`.
export function closedError(method: string, checked: string, owner: string): DOMException {
  return domException("InvalidStateError", `${prefix(method, owner)}Cannot call '${checked}' on a closed codec.`);
}

export function unconfiguredError(method: string, owner: string): DOMException {
  return domException("InvalidStateError", `${prefix(method, owner)}Cannot call '${method}' on an unconfigured codec.`);
}

export function abortError(closing: boolean): DOMException {
  return domException("AbortError", closing ? "Aborted due to close()" : "Aborted due to reset()");
}

// A callback the program gave, called as Chrome's `InvokeAndReportException`
// calls one: what it throws is reported and the codec carries on.
export function report(e: unknown): void {
  queueMicrotask(() => {
    throw e;
  });
}
